import type { UpdateCheckResult } from "../types";

const LAUNCH_KEY = "cb-update-check-on-launch";
const HIDDEN_KEY = "cb-update-hidden-version";

export interface UpdateState {
  /** The last answer from GitHub, from launch or from Settings. */
  result: UpdateCheckResult | null;
  checkOnLaunch: boolean;
  /** The version whose notice the user closed. */
  hidden: string | null;
}

/** The version to announce, or null. A closed notice comes back for the next version only. */
export function versionToAnnounce({ result, hidden }: UpdateState): string | null {
  if (result?.status !== "update_available" || !result.latest_version) return null;
  return result.latest_version === hidden ? null : result.latest_version;
}

const read = (key: string) => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};
const write = (key: string, value: string) => {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Only this session then.
  }
};

export class UpdateStore {
  private state: UpdateState = {
    result: null,
    checkOnLaunch: read(LAUNCH_KEY) !== "off",
    hidden: read(HIDDEN_KEY),
  };
  private listeners = new Set<() => void>();
  private launched = false;

  constructor(private readonly fetchLatest: () => Promise<UpdateCheckResult>) {}

  getState = () => this.state;
  subscribe = (f: () => void) => {
    this.listeners.add(f);
    return () => void this.listeners.delete(f);
  };
  private set(patch: Partial<UpdateState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((f) => f());
  }

  /** Once per start. Says nothing when it fails: benches are often offline. */
  launch = async () => {
    if (this.launched || !this.state.checkOnLaunch) return;
    this.launched = true;
    await this.check().catch(() => {});
  };

  check = async (): Promise<UpdateCheckResult> => {
    const result = await this.fetchLatest();
    this.set({ result });
    return result;
  };

  hide = (version: string) => {
    write(HIDDEN_KEY, version);
    this.set({ hidden: version });
  };

  setCheckOnLaunch = (on: boolean) => {
    write(LAUNCH_KEY, on ? "on" : "off");
    this.set({ checkOnLaunch: on });
  };
}
