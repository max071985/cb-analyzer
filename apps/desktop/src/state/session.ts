import { useSyncExternalStore } from "react";
import { api } from "../api";
import type { ShellStrings } from "./strings";
import type { ToastInput } from "../ui";
import type {
  AlignmentMode,
  BoardSide,
  InspectionPayload,
  InspectionRecord,
  ProfileRecord,
  ThroughBoardMatch,
  WatchFolderSummary,
} from "../types";
import type { ThemeDef } from "../theme/types";
import { rememberReferenceScale, type UvcScale } from "../captureMethods";
import type { CaptureTarget } from "./cameraWatch";

export type BusyKind = "inspect" | "reference" | "align";
/** A failed capture, with what is needed to retry it. */
export interface CaptureError {
  kind: BusyKind;
  message: string;
  path?: string;
  /** Camera mode the failed attempt used. */
  mode?: AlignmentMode;
  /** Aim was open when the capture came in; going back reopens it. */
  fromLive?: boolean;
}
export type DragKind = "capture" | "reference" | "board" | "theme" | "unsupported";

export const resultKey = (profileId: string, side: BoardSide) => `${profileId}|${side}`;
export const otherSide = (s: BoardSide): BoardSide => (s === "front" ? "back" : "front");
export const hasReference = (rec: ProfileRecord | null | undefined, side: BoardSide) =>
  !!rec && !!(side === "front" ? rec.golden_front_file : rec.golden_back_file);

const BOARD_KEY = "cb-analyzer-board";

export interface SessionState {
  loaded: boolean;
  boards: ProfileRecord[];
  boardId: string | null;
  side: BoardSide;
  mode: AlignmentMode;
  /** Aim (live alignment) shown in place of the stage. */
  live: boolean;
  /** Results keyed `${profileId}|${side}`. */
  results: Record<string, InspectionPayload>;
  pending: Record<string, { count: number; kind: BusyKind }>;
  errors: Record<string, CaptureError>;
  /** Through-board matches per board id. */
  through: Record<string, ThroughBoardMatch[]>;
  history: Record<string, InspectionRecord[]>;
  watchDir: string | null;
  warm: { deadline: number; total: number } | null;
  /** Files being dragged over the window, classified. */
  drag: { kind: DragKind; count: number } | null;
}

const INITIAL: SessionState = {
  loaded: false,
  boards: [],
  boardId: null,
  side: "front",
  mode: "handheld",
  live: false,
  results: {},
  pending: {},
  errors: {},
  through: {},
  history: {},
  watchDir: null,
  warm: null,
  drag: null,
};

function msg(e: unknown): string {
  const t = typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
  return t.replace(/^Error:\s*/, "");
}

function folderTail(path: string): string {
  return path.split(/[\\/]+/).filter(Boolean).pop() || path;
}

function ext(path: string): string {
  const m = /\.([A-Za-z0-9]+)$/.exec(path);
  return m ? m[1].toLowerCase() : "";
}

export function classifyPath(path: string, referenceMode: boolean): DragKind {
  const e = ext(path);
  if (e === "jpg" || e === "jpeg" || e === "fff") return referenceMode ? "reference" : "capture";
  if (e === "cbprofile") return "board";
  if (e === "cbtheme") return "theme";
  return "unsupported";
}

export interface Env {
  toast: (t: ToastInput) => void;
  s: ShellStrings;
  installTheme: (path: string) => Promise<ThemeDef>;
}

/** One store for the whole session. Actions always read the latest state, so listeners that
 *  were registered once never see stale closures. */
export class SessionStore {
  state: SessionState = INITIAL;
  env: Env = { toast: () => {}, s: undefined as unknown as ShellStrings, installTheme: () => Promise.reject() };
  private listeners = new Set<() => void>();
  private chain: Promise<void> = Promise.resolve();
  private warmTimer: ReturnType<typeof setTimeout> | undefined;
  private initToken = 0;
  private fileInterceptor: ((path: string) => void) | null = null;

  setFileInterceptor = (fn: ((path: string) => void) | null) => {
    this.fileInterceptor = fn;
  };

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getState = () => this.state;

  private set(patch: Partial<SessionState> | ((s: SessionState) => Partial<SessionState>)) {
    const p = typeof patch === "function" ? patch(this.state) : patch;
    this.state = { ...this.state, ...p };
    this.listeners.forEach((l) => l());
  }

  private toast(t: ToastInput) {
    this.env.toast(t);
  }

  get current(): ProfileRecord | null {
    return this.state.boards.find((b) => b.profile.id === this.state.boardId) ?? null;
  }

  // ---- boards ----------------------------------------------------------------------------
  init = async () => {
    const token = ++this.initToken;
    try {
      await this.refreshBoards();
    } catch (e) {
      if (token !== this.initToken) return;
      this.set({ loaded: true });
      this.toast({ message: this.env.s.loadFailed(msg(e)), tone: "error", action: { label: this.env.s.retry, onClick: () => void this.init() } });
    }
  };

  /** Reloads the list; keeps the selection unless `prefer` is given. */
  refreshBoards = async (prefer?: string) => {
    const list = await api.listProfiles();
    const st = this.state;
    let id = prefer && list.some((b) => b.profile.id === prefer) ? prefer : null;
    if (!id && st.boardId && list.some((b) => b.profile.id === st.boardId)) id = st.boardId;
    if (!id) {
      let stored: string | null = null;
      try {
        stored = localStorage.getItem(BOARD_KEY);
      } catch {
        /* ignore */
      }
      id = list.find((b) => b.profile.id === stored)?.profile.id ?? list[0]?.profile.id ?? null;
    }
    this.set({ boards: list, loaded: true });
    if (id !== this.state.boardId) this.selectBoard(id);
    else if (id) void this.loadHistory(id);
  };

  selectBoard = (id: string | null) => {
    const rec = this.state.boards.find((b) => b.profile.id === id) ?? null;
    if (!rec) {
      this.set({ boardId: null, live: false });
      return;
    }
    try {
      localStorage.setItem(BOARD_KEY, rec.profile.id);
    } catch {
      /* ignore */
    }
    this.set({ boardId: rec.profile.id, mode: rec.profile.alignment_mode, live: false });
    void this.loadHistory(rec.profile.id);
  };

  setSide = (side: BoardSide) => {
    if (side === this.state.side) return;
    this.set({ side });
    // Aim needs a reference on this side
    if (this.state.live && !hasReference(this.current, side)) this.set({ live: false });
  };
  flipSide = () => this.setSide(otherSide(this.state.side));
  setMode = (mode: AlignmentMode) => this.set({ mode });
  setLive = (live: boolean) => this.set({ live: live && hasReference(this.current, this.state.side) });

  boardSaved = (rec: ProfileRecord) => {
    const exists = this.state.boards.some((b) => b.profile.id === rec.profile.id);
    this.set((s) => ({
      boards: exists ? s.boards.map((b) => (b.profile.id === rec.profile.id ? rec : b)) : [...s.boards, rec],
    }));
    if (!exists || this.state.boardId === null) this.selectBoard(rec.profile.id);
    else if (this.state.boardId === rec.profile.id) this.set({ mode: rec.profile.alignment_mode });
  };

  boardDeleted = (id: string) => {
    const drop = <T,>(o: Record<string, T>, byPrefix: boolean) =>
      Object.fromEntries(Object.entries(o).filter(([k]) => (byPrefix ? !k.startsWith(id + "|") : k !== id)));
    const boards = this.state.boards.filter((b) => b.profile.id !== id);
    this.set((s) => ({
      boards,
      results: drop(s.results, true),
      pending: drop(s.pending, true),
      errors: drop(s.errors, true),
      through: drop(s.through, false),
      history: drop(s.history, false),
    }));
    if (this.state.boardId === id) this.selectBoard(boards[0]?.profile.id ?? null);
    void this.refreshBoards().catch(() => {});
  };

  referenceChanged = (id: string, side: BoardSide) => {
    this.dropResult(id, side);
    void this.refreshBoards().catch(() => {});
  };

  private dropResult(id: string, side: BoardSide) {
    const k = resultKey(id, side);
    const { [k]: _r, ...results } = this.state.results;
    const { [k]: _e, ...errors } = this.state.errors;
    const { [id]: _t, ...through } = this.state.through;
    this.set({ results, errors, through });
  }

  importBoard = async (path?: string) => {
    try {
      const p = path ?? (await api.pickOpenBundle(this.env.s.pickImport));
      if (!p) return;
      const rec = await api.importProfileBundle(p, "replace");
      // It may have overwritten a board that has results on screen.
      this.dropResult(rec.profile.id, "front");
      this.dropResult(rec.profile.id, "back");
      await this.refreshBoards(rec.profile.id);
      this.toast({ message: this.env.s.imported(rec.profile.name), tone: "ok" });
    } catch (e) {
      this.toast({ message: this.env.s.importFailed(msg(e)), tone: "error" });
    }
  };

  exportBoard = async (id: string) => {
    const rec = this.state.boards.find((b) => b.profile.id === id);
    if (!rec) return;
    try {
      const name = rec.profile.name.replace(/[\\/:*?"<>|]+/g, " ").trim() || "board";
      const out = await api.pickSaveBundle(name, this.env.s.pickExport);
      if (!out) return;
      const written = await api.exportProfileBundle(id, out);
      this.toast({ message: this.env.s.exportedBoard(written || out), tone: "ok" });
    } catch (e) {
      this.toast({ message: this.env.s.exportBoardFailed(msg(e)), tone: "error" });
    }
  };

  // ---- inspections (serialised) ----------------------------------------------------------
  private enqueue(
    id: string,
    side: BoardSide,
    kind: BusyKind,
    run: () => Promise<void>,
    ctx?: { path: string; mode: AlignmentMode; fromLive?: boolean },
  ) {
    const key = resultKey(id, side);
    const { [key]: _e, ...errors } = this.state.errors;
    this.set((s) => ({
      errors,
      pending: { ...s.pending, [key]: { count: (s.pending[key]?.count ?? 0) + 1, kind } },
    }));
    this.chain = this.chain.then(async () => {
      try {
        await run();
      } catch (e) {
        if (this.state.boards.some((b) => b.profile.id === id)) {
          const message = msg(e);
          const keepsResult = !!this.state.results[key] && kind === "align";
          if (keepsResult) {
            // a failed hand alignment must not wipe the result on screen
            this.toast({ message: this.env.s.manualFailed(message), tone: "error" });
          } else {
            this.set((s) => ({ errors: { ...s.errors, [key]: { kind, message, path: ctx?.path, mode: ctx?.mode, fromLive: ctx?.fromLive } } }));
          }
        }
      } finally {
        this.set((s) => {
          const cur = s.pending[key];
          if (!cur) return {};
          const { [key]: _x, ...rest } = s.pending;
          return { pending: cur.count > 1 ? { ...rest, [key]: { ...cur, count: cur.count - 1 } } : rest };
        });
      }
    });
  }

  /** Back to the start screen for the current board and side: leaves Aim and clears the result
   *  or error on screen (past inspections stay in the history). */
  goHome = () => {
    const rec = this.current;
    if (this.state.live) this.set({ live: false });
    if (rec) this.dropResult(rec.profile.id, this.state.side);
  };

  /** Leaves the error state for the result that was there before. */
  dismissError = (id: string, side: BoardSide) => {
    const { [resultKey(id, side)]: _e, ...errors } = this.state.errors;
    this.set({ errors });
  };

  /** Drops a capture flagged as a poor match and returns to the view from before it: the earlier
   *  result, the start screen, or Aim if the capture came from there. */
  cancelPoorMatch = (id: string, side: BoardSide) => {
    const key = resultKey(id, side);
    const err = this.state.errors[key];
    this.dismissError(id, side);
    if (err?.fromLive && this.state.boardId === id && this.state.side === side && !this.state.pending[key]) this.setLive(true);
  };

  /** The capture was flagged as a poor match for the reference and the user chose to go ahead. */
  proceedPoorMatch = (id: string, side: BoardSide) => {
    const err = this.state.errors[resultKey(id, side)];
    if (!err?.path || this.state.boardId !== id || this.state.side !== side) return;
    this.inspectPath(err.path, { mode: err.mode, allowPoorMatch: true });
  };

  private fileResult(res: InspectionPayload, fallbackId: string, fallbackSide: BoardSide) {
    const id = res.report.profile_id || fallbackId;
    const side = res.report.side || fallbackSide;
    // The board may have been deleted while this ran.
    if (!this.state.boards.some((b) => b.profile.id === id)) return;
    const key = resultKey(id, side);
    const { [id]: _t, ...through } = this.state.through;
    const { [key]: _e, ...errors } = this.state.errors;
    this.set((s) => ({
      results: { ...s.results, [key]: res },
      errors,
      through,
    }));
    void this.loadHistory(id);
    const other = this.state.results[resultKey(id, otherSide(side))];
    if (!other) return;
    const [front, back] = side === "front" ? [res, other] : [other, res];
    api
      .correlateSides(front.report, back.report)
      .then((m) => {
        const r = this.state.results;
        if (r[key] === res && r[resultKey(id, otherSide(side))] === other) {
          this.set((s) => ({ through: { ...s.through, [id]: m } }));
        }
      })
      .catch(() => {});
  }

  loadHistory = async (id: string) => {
    try {
      const h = await api.listInspections(id);
      this.set((s) => ({ history: { ...s.history, [id]: h } }));
    } catch {
      /* history is optional */
    }
  };

  /**
   * Inspects `path`, or makes it the reference when the side has none. `opts.mode` overrides the
   * session's camera mode for this one capture (used by "Retry in Stand mode"; the backend itself
   * switches calibrated video captures to Stand). `opts.scale` is the locked scale of a calibrated
   * video capture, remembered when it becomes the reference.
   */
  inspectPath = (path: string, opts?: { mode?: AlignmentMode; scale?: UvcScale; allowPoorMatch?: boolean; target?: CaptureTarget }) => {
    const rec = this.current;
    if (!rec) {
      this.toast({ message: this.env.s.addBoardFirst, tone: "error" });
      return;
    }
    const side = this.state.side;
    const mode = opts?.mode ?? this.state.mode;
    const id = rec.profile.id;
    const fromLive = this.state.live;
    if (fromLive) this.set({ live: false });
    const inspect = async () =>
      this.fileResult(await api.runInspectionFromPath(id, side, mode, path, opts?.allowPoorMatch), id, side);
    const ctx = { path, mode, fromLive };
    if (hasReference(rec, side)) {
      this.enqueue(id, side, "inspect", inspect, ctx);
      return;
    }
    this.enqueue(id, side, "reference", async () => {
      // An earlier file in the queue may have become the reference: never overwrite it.
      if (hasReference(this.state.boards.find((b) => b.profile.id === id), side)) return this.enqueue(id, side, "inspect", inspect, ctx);
      const g = await api.uploadGoldenFromPath(id, side, path);
      if (opts?.scale) {
        const refFile = side === "front" ? g.record.golden_front_file : g.record.golden_back_file;
        rememberReferenceScale(id, side, refFile, opts.scale);
      }
      this.dropResult(id, side);
      this.set((s) => ({ boards: s.boards.map((b) => (b.profile.id === id ? g.record : b)) }));
      this.toast({ message: this.env.s.referenceSaved(side === "front" ? this.env.s.sideFront : this.env.s.sideBack), tone: "ok" });
    });
  };

  /** Runs the capture that just failed to align again, in Stand mode. */
  retryInStand = (id: string, side: BoardSide) => {
    const err = this.state.errors[resultKey(id, side)];
    if (!err?.path || this.state.boardId !== id || this.state.side !== side) return;
    this.inspectPath(err.path, { mode: "fixed" });
  };

  chooseCapture = async () => {
    const rec = this.current;
    if (!rec) return;
    try {
      const ref = !hasReference(rec, this.state.side);
      const p = await api.pickJpegFile(ref ? this.env.s.pickReference : this.env.s.pickCapture);
      if (p) this.inspectPath(p);
    } catch (e) {
      this.toast({ message: msg(e), tone: "error" });
    }
  };

  runManual = (uut: [number, number][], gold: [number, number][]) => {
    const rec = this.current;
    if (!rec) return;
    const id = rec.profile.id;
    const side = this.state.side;
    const shown = this.state.results[resultKey(id, side)];
    if (!shown) return;
    this.enqueue(id, side, "align", async () => {
      this.fileResult(await api.runManualAlignment(shown.inspection_id, id, side, uut, gold), id, side);
    });
  };

  exportReport = async () => {
    const rec = this.current;
    const { side } = this.state;
    const shown = rec && this.state.results[resultKey(rec.profile.id, side)];
    if (!rec || !shown) return;
    try {
      const dir = await api.pickDirectory(this.env.s.pickReport);
      if (!dir) return;
      const out = await api.exportHtmlReport(shown.inspection_id, rec.profile.id, side, dir);
      this.toast({ message: this.env.s.reportSaved(out), tone: "ok" });
    } catch (e) {
      this.toast({ message: this.env.s.reportFailed(msg(e)), tone: "error" });
    }
  };

  // ---- watch folder ----------------------------------------------------------------------
  chooseWatch = async () => {
    try {
      const dir = await api.pickDirectory(this.env.s.pickWatch);
      if (dir) await this.startWatch(dir);
    } catch (e) {
      this.toast({ message: this.env.s.watchFailed(msg(e)), tone: "error" });
    }
  };
  startWatch = async (dir: string) => {
    try {
      const summary = await api.startWatchFolder(dir);
      this.set({ watchDir: dir });
      this.explainWatch(dir, summary);
    } catch (e) {
      this.toast({ message: this.env.s.watchFailed(msg(e)), tone: "error" });
    }
  };
  /** Tells the user what watching this folder will and will not pick up. */
  private explainWatch(dir: string, w: WatchFolderSummary) {
    const s = this.env.s;
    const sub = w.subfolders_with_captures[0];
    if (w.captures_here === 0 && sub) {
      this.toast({
        tone: "error",
        message: s.watchWrongLevel(sub.name, sub.captures),
        action: { label: s.watchSubfolder(sub.name), onClick: () => void this.startWatch(sub.path) },
      });
      return;
    }
    if (w.captures_here === 0 && w.other_images_here > 0) {
      this.toast({ tone: "error", message: s.watchOnlyImages(w.other_images_here) });
      return;
    }
    // In the board editor new files become the reference, and the editor says so itself.
    if (this.fileInterceptor) return;
    const rec = this.current;
    if (rec && !hasReference(rec, this.state.side)) {
      this.toast({ tone: "info", message: s.watchNeedsReference(this.state.side === "front" ? s.sideFront : s.sideBack) });
      return;
    }
    this.toast({ tone: "info", message: w.captures_here > 0 ? s.watchStartedExisting(w.captures_here) : s.watchStarted(folderTail(dir)) });
  }

  stopWatch = async () => {
    try {
      await api.stopWatchFolder();
    } catch (e) {
      this.toast({ message: msg(e), tone: "error" });
    }
    this.set({ watchDir: null });
  };

  /** `flir-file-detected`: the backend emits once per finished file. */
  onFileDetected = (path: string | null | undefined) => {
    if (!path) return;
    if (this.fileInterceptor) {
      this.fileInterceptor(path);
      return;
    }
    const rec = this.current;
    if (!rec) return;
    const { side } = this.state;
    if (!hasReference(rec, side)) {
      this.toast({ message: this.env.s.watchSkipped(side === "front" ? this.env.s.sideFront : this.env.s.sideBack), tone: "info" });
      return;
    }
    this.inspectPath(path);
  };

  // ---- warm-up (deadline based) ----------------------------------------------------------
  startWarm = () => {
    const rec = this.current;
    if (!rec) return;
    const total = Math.max(1, rec.profile.soak_time_s);
    clearTimeout(this.warmTimer);
    this.set({ warm: { deadline: Date.now() + total * 1000, total } });
    this.warmTimer = setTimeout(this.checkWarm, total * 1000 + 50);
  };
  cancelWarm = () => {
    clearTimeout(this.warmTimer);
    this.set({ warm: null });
  };
  checkWarm = () => {
    const w = this.state.warm;
    if (!w || Date.now() < w.deadline) return;
    clearTimeout(this.warmTimer);
    this.set({ warm: null });
    this.toast({ message: this.env.s.warmDone, tone: "ok" });
  };

  // ---- drag and drop ---------------------------------------------------------------------
  onDrag = (e: { type: string; paths?: string[] }) => {
    const rec = this.current;
    const refMode = !!rec && !hasReference(rec, this.state.side);
    // Under a modal dialog only themes are accepted (Settings); everything else would act behind it.
    const modal = typeof document !== "undefined" && !!document.querySelector("dialog[open]");
    if (e.type === "enter" || e.type === "over") {
      if (e.type === "enter" && e.paths) {
        const kinds = e.paths.map((p) => classifyPath(p, refMode));
        const first = kinds.find((k) => k !== "unsupported") ?? "unsupported";
        if (modal && first !== "theme") this.set({ drag: null });
        else this.set({ drag: { kind: first, count: kinds.filter((k) => k === first).length } });
      }
    } else if (e.type === "leave") {
      this.set({ drag: null });
    } else if (e.type === "drop") {
      this.set({ drag: null });
      void this.dropPaths(modal ? (e.paths ?? []).filter((p) => classifyPath(p, false) === "theme") : (e.paths ?? []));
    }
  };

  dropPaths = async (paths: string[]) => {
    const captures = paths.filter((p) => classifyPath(p, false) === "capture");
    if (captures.length > 1 && this.current && !hasReference(this.current, this.state.side)) {
      // Which of them is the good board? Guessing would poison every later comparison.
      this.toast({ message: this.env.s.oneReference, tone: "error" });
      return;
    }
    for (const p of paths) {
      const kind = classifyPath(p, false);
      try {
        if (kind === "capture") this.inspectPath(p);
        else if (kind === "board") await this.importBoard(p);
        else if (kind === "theme") {
          const t = await this.env.installTheme(p);
          this.toast({ message: this.env.s.themeInstalled(t.name), tone: "ok" });
        } else this.toast({ message: this.env.s.unsupported, tone: "error" });
      } catch (e) {
        this.toast({ message: kind === "theme" ? this.env.s.themeFailed(msg(e)) : msg(e), tone: "error" });
      }
    }
  };
}

export function useSession(store: SessionStore): SessionState {
  return useSyncExternalStore(store.subscribe, store.getState);
}
