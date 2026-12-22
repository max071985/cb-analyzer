import type { CaptureTarget } from "../../state/cameraWatch";
import type { CameraCaptureEvent, CameraDeviceInfo, CameraWatchErrorEvent } from "../../types";

export interface WatchDeps {
  start(deviceId: string): Promise<unknown>;
  stop(): Promise<unknown>;
  listCameras(): Promise<CameraDeviceInfo[]>;
  /** Attaches the two backend event listeners; called once, before the first start. */
  listen(onCapture: (e: CameraCaptureEvent) => void, onError: (e: CameraWatchErrorEvent) => void): Promise<unknown>;
}

/** What the app does with what happens to the watch. Set by the UI, which owns the texts. */
export interface WatchNotices {
  imported(fileName: string): void;
  startFailed(message: string): void;
  importFailed(fileName: string | null, message: string): void;
  ended(message: string): void;
  /** A capture while no view is waiting for one. */
  unclaimed(path: string): void;
}

export interface WatchConsumer {
  /** false: receives captures but never starts or keeps a watch (the board editor). */
  importer: boolean;
  /** Asked when a capture arrives. */
  target(): CaptureTarget | null;
  deliver(e: CameraCaptureEvent, target: CaptureTarget | null): void;
}

export interface WatchHandle {
  /** The FLIR camera this view shows, or null while it shows none. */
  setDevice(deviceId: string | null): void;
  remove(): void;
}

export interface WatchState {
  /** The "Auto-import" switch. */
  enabled: boolean;
  status: "off" | "starting" | "watching";
  /** Why nothing is watching although it was asked for. */
  error: string | null;
}

interface Entry extends WatchConsumer {
  device: string | null;
}

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** The one owner of the backend's single camera watch. */
export class CameraWatchStore {
  notices: WatchNotices = {
    imported: () => {},
    startFailed: () => {},
    importFailed: () => {},
    ended: () => {},
    unclaimed: () => {},
  };
  private state: WatchState = { enabled: true, status: "off", error: null };
  private listeners = new Set<() => void>();
  private stack: Entry[] = [];
  /** A capture was auto-imported, so the watch outlives the views that started it. */
  private kept = false;
  /** The device ID the backend is watching, and the one a start is in flight for. */
  private actual: string | null = null;
  private starting: string | null = null;
  private lastDevice: string | null = null;
  private listening: Promise<unknown> | null = null;
  private chain: Promise<void> = Promise.resolve();

  constructor(private deps: WatchDeps) {}

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  };
  getState = () => this.state;

  /** Resolves when every queued start and stop has finished. */
  idle = () => this.chain;

  register(consumer: WatchConsumer): WatchHandle {
    const entry: Entry = Object.assign(consumer, { device: null });
    // A view that opens starts with auto-import on; one stacked on another leaves the switch alone.
    if (entry.importer && (this.state.error !== null || !this.stack.some((c) => c.importer))) {
      this.publish({ enabled: true, error: null });
    }
    this.stack.push(entry);
    this.reconcile();
    return {
      setDevice: (deviceId) => {
        entry.device = deviceId;
        this.reconcile();
      },
      remove: () => {
        this.stack = this.stack.filter((c) => c !== entry);
        this.reconcile();
      },
    };
  }

  setEnabled = (on: boolean) => {
    if (!on) this.kept = false;
    // Retried with no view open: keep watching on behalf of nobody.
    else if (!this.stack.some((c) => c.importer)) this.kept = true;
    this.publish({ enabled: on, error: null });
    this.reconcile();
  };

  /** The camera watched although no view shows it, to go on with after a restart. */
  keptDevice = () => (this.kept ? this.actual : null);
  resume = (deviceId: string) => {
    this.lastDevice = deviceId;
    this.setEnabled(true);
  };

  private publish(patch: Partial<WatchState> = {}) {
    const status = this.actual !== null ? "watching" : this.starting !== null ? "starting" : "off";
    const next = { ...this.state, ...patch, status } as WatchState;
    if (next.enabled === this.state.enabled && next.status === this.state.status && next.error === this.state.error) return;
    this.state = next;
    this.listeners.forEach((l) => l());
  }

  private wantedDevice(): string | null {
    if (!this.state.enabled) return null;
    const importers = this.stack.filter((c) => c.importer);
    // A live watch is never restarted for a changed device list: the backend follows the camera.
    if (this.actual !== null && (importers.length > 0 || this.kept)) return this.actual;
    const top = importers.reverse().find((c) => c.device !== null);
    if (top) return top.device;
    return this.kept ? this.lastDevice : null;
  }

  /** Starts and stops run one at a time, each deciding from what is wanted when its turn comes. */
  private reconcile() {
    this.chain = this.chain.then(() => this.step()).catch(() => {});
  }

  private async step() {
    if (this.wantedDevice() === this.actual) return;
    if (this.actual !== null) {
      this.actual = null;
      await this.deps.stop().catch(() => {});
      this.publish();
    }
    let id = this.wantedDevice();
    if (id === null) return;
    this.starting = id;
    this.publish();
    try {
      this.listening ??= this.deps.listen(this.onCapture, this.onError);
      await this.listening.catch((e: unknown) => {
        this.listening = null;
        throw e;
      });
      // With no view to say which camera is there now, the remembered ID may be out of date.
      if (!this.stack.some((c) => c.importer && c.device !== null)) {
        const cameras = await this.deps.listCameras();
        const flir = cameras.find((c) => c.is_flir && c.device_id === id) ?? cameras.find((c) => c.is_flir);
        if (flir) this.starting = id = flir.device_id;
      }
      // Remembered before the attempt, so that retrying a failed one knows what to start.
      this.lastDevice = id;
      await this.deps.start(id);
      this.actual = id;
      this.starting = null;
      this.publish();
    } catch (e) {
      this.starting = null;
      // Closed while it was starting: there is nobody to tell.
      if (this.wantedDevice() === null) {
        this.publish();
        return;
      }
      this.kept = false;
      this.publish({ enabled: false, error: errText(e) });
      this.notices.startFailed(errText(e));
    }
  }

  private isCurrent(watched: string) {
    return this.state.enabled && (watched === this.actual || watched === this.starting);
  }

  private onCapture = (e: CameraCaptureEvent) => {
    if (!this.isCurrent(e.watched_device_id)) return;
    // Set before delivering: delivery usually closes the view that started the watch.
    this.kept = true;
    this.notices.imported(e.file_name);
    const top = this.stack[this.stack.length - 1];
    if (top) top.deliver(e, top.target());
    else this.notices.unclaimed(e.local_path);
  };

  private onError = (e: CameraWatchErrorEvent) => {
    if (!this.isCurrent(e.watched_device_id)) return;
    if (!e.fatal) {
      this.notices.importFailed(e.file_name, e.message);
      return;
    }
    this.actual = null;
    this.kept = false;
    this.publish({ enabled: false, error: e.message });
    this.notices.ended(e.message);
  };
}
