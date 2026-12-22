import { beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateCheckResult } from "../types";
import { UpdateStore, versionToAnnounce } from "./updates";

const answer = (latest: string, status: UpdateCheckResult["status"] = "update_available") =>
  ({ status, current_version: "0.4.0", latest_version: latest }) as UpdateCheckResult;

let saved: Record<string, string>;
beforeEach(() => {
  saved = {};
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => saved[k] ?? null,
    setItem: (k: string, v: string) => void (saved[k] = v),
  });
});

const announced = (s: UpdateStore) => versionToAnnounce(s.getState());

describe("the update notice", () => {
  it("announces a newer version, checking once per start", async () => {
    const ask = vi.fn(async () => answer("0.5.0"));
    const store = new UpdateStore(ask);
    await store.launch();
    await store.launch();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(announced(store)).toBe("0.5.0");
  });

  it("says nothing when up to date, without releases or offline", async () => {
    for (const status of ["up_to_date", "no_releases"] as const) {
      const store = new UpdateStore(async () => answer("0.4.0", status));
      await store.launch();
      expect(announced(store)).toBeNull();
    }
    const offline = new UpdateStore(() => Promise.reject("Could not reach GitHub."));
    await expect(offline.launch()).resolves.toBeUndefined();
    expect(announced(offline)).toBeNull();
  });

  it("does not repeat a closed notice after a restart, but announces the next version", async () => {
    const first = new UpdateStore(async () => answer("0.5.0"));
    await first.launch();
    first.hide("0.5.0");
    expect(announced(first)).toBeNull();

    const again = new UpdateStore(async () => answer("0.5.0"));
    await again.launch();
    expect(announced(again)).toBeNull();

    const next = new UpdateStore(async () => answer("0.5.1"));
    await next.launch();
    expect(announced(next)).toBe("0.5.1");
  });

  it("does not go online at start when switched off, and remembers that", async () => {
    new UpdateStore(async () => answer("0.5.0")).setCheckOnLaunch(false);
    const ask = vi.fn(async () => answer("0.5.0"));
    const store = new UpdateStore(ask);
    await store.launch();
    expect(ask).not.toHaveBeenCalled();
    await store.check();
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("reports a failed check that the user asked for", async () => {
    await expect(new UpdateStore(() => Promise.reject("no")).check()).rejects.toBe("no");
  });
});
