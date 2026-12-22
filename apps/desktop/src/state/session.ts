import { useSyncExternalStore } from "react";
import { api } from "../api";
import type { ShellStrings } from "./strings";
import type { ToastInput } from "../ui";
import type {
  AlignmentMode,
  BoardProfile,
  BoardSide,
  BundlePreview,
  ImportPolicy,
  InspectionPayload,
  InspectionRecord,
  ProfileRecord,
  ThroughBoardMatch,
  WatchFolderSummary,
  WatchStoppedEvent,
} from "../types";
import type { ThemeDef } from "../theme/types";
import { rememberReferenceScale, type UvcScale } from "../captureMethods";
import type { CaptureTarget } from "./cameraWatch";
import { affectsAnalysis, fileName, hiddenSettings, samePath } from "./results";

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
  /** Locked scale of a calibrated-video capture, so a retry can remember it too. */
  scale?: UvcScale;
  /** The inspection never answered. */
  timedOut?: boolean;
}
/** A capture from a batch or a watched folder that failed while others went on. */
export interface FailedCapture {
  id: number;
  path: string;
  message: string;
  kind: BusyKind;
  mode?: AlignmentMode;
  scale?: UvcScale;
}
/** What a result came from, so it can be inspected again and read with the settings it used. */
export interface ResultOrigin {
  path: string;
  mode: AlignmentMode;
  allowPoorMatch: boolean;
  profile: BoardProfile;
}
/** The result an action was asked for; it must not be redirected to a later one. */
export interface ShownResult {
  boardId: string;
  side: BoardSide;
  inspectionId: string;
}
/** A question or notice about an imported board that waits for an answer. */
export interface ImportAsk {
  kind: "conflict" | "hidden";
  preview: BundlePreview;
  answer: (policy: ImportPolicy | null) => void;
}

/** After this the queue moves on, so one hung command cannot block every later inspection. */
export const RUN_TIMEOUT_MS = 180_000;
export type DragKind = "capture" | "reference" | "board" | "theme" | "unsupported";

export const resultKey = (profileId: string, side: BoardSide) => `${profileId}|${side}`;
export const otherSide = (s: BoardSide): BoardSide => (s === "front" ? "back" : "front");
export const hasReference = (rec: ProfileRecord | null | undefined, side: BoardSide) =>
  !!rec && !!(side === "front" ? rec.golden_front_file : rec.golden_back_file);

const BOARD_KEY = "cb-analyzer-board";

/** What to reopen after a restart. Written by one version of the app and read by another. */
export interface Resume {
  boardId: string | null;
  side: BoardSide;
  mode: AlignmentMode;
  live: boolean;
  watchDir: string | null;
  warm: SessionState["warm"];
  failures: Record<string, FailedCapture[]>;
  /** The results of the current board. */
  captures: { side: BoardSide; path: string; mode: AlignmentMode; allowPoorMatch: boolean }[];
}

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
  failures: Record<string, FailedCapture[]>;
  origins: Record<string, ResultOrigin>;
  /** Results made with board settings that have changed since. */
  stale: Record<string, boolean>;
  importAsk: ImportAsk | null;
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
  failures: {},
  origins: {},
  stale: {},
  importAsk: null,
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
  private importChain: Promise<void> = Promise.resolve();
  /** Captures queued for a key since it was last idle: how many, and how they ended. */
  private bursts = new Map<string, { total: number; ok: number }>();
  private nextFailure = 1;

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
      const unreadable = await api.listUnreadableBoards().catch(() => []);
      if (token === this.initToken && unreadable.length) {
        this.toast({ message: this.env.s.unreadableBoards(unreadable), tone: "error" });
      }
    } catch (e) {
      if (token !== this.initToken) return;
      this.set({ loaded: true });
      this.toast({ message: this.env.s.loadFailed(msg(e)), tone: "error", action: { label: this.env.s.retry, onClick: () => void this.init() } });
    }
  };

  /** Reloads the list; keeps the selection unless `prefer` is given. */
  refreshBoards = async (prefer?: string) => {
    const list = await api.listProfiles();
    // settings may have changed behind the screen, e.g. by an import that then failed
    for (const b of list) {
      const old = this.state.boards.find((x) => x.profile.id === b.profile.id);
      if (old) this.markStale(old.profile, b.profile);
    }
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
    const old = this.state.boards.find((b) => b.profile.id === rec.profile.id);
    const exists = !!old;
    if (old) this.markStale(old.profile, rec.profile);
    this.set((s) => ({
      boards: exists ? s.boards.map((b) => (b.profile.id === rec.profile.id ? rec : b)) : [...s.boards, rec],
    }));
    if (!exists || this.state.boardId === null) this.selectBoard(rec.profile.id);
    else if (this.state.boardId === rec.profile.id) this.set({ mode: rec.profile.alignment_mode });
  };

  /** Results made with other settings stay on screen, marked; they are never silently kept. */
  private markStale(before: BoardProfile, after: BoardProfile) {
    const id = after.id;
    const stale = { ...this.state.stale };
    let changed = false;
    for (const side of ["front", "back"] as const) {
      const k = resultKey(id, side);
      if (!this.state.results[k]) continue;
      if (affectsAnalysis(this.state.origins[k]?.profile ?? before, after)) {
        stale[k] = true;
        changed = true;
      }
    }
    if (!changed) return;
    const { [id]: _t, ...through } = this.state.through;
    this.set({ stale, through });
  }

  boardDeleted = (id: string) => {
    const drop = <T,>(o: Record<string, T>, byPrefix: boolean) =>
      Object.fromEntries(Object.entries(o).filter(([k]) => (byPrefix ? !k.startsWith(id + "|") : k !== id)));
    const boards = this.state.boards.filter((b) => b.profile.id !== id);
    this.set((s) => ({
      boards,
      results: drop(s.results, true),
      pending: drop(s.pending, true),
      errors: drop(s.errors, true),
      failures: drop(s.failures, true),
      origins: drop(s.origins, true),
      stale: drop(s.stale, true),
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
    const { [k]: _o, ...origins } = this.state.origins;
    const { [k]: _s, ...stale } = this.state.stale;
    const { [id]: _t, ...through } = this.state.through;
    this.set({ results, errors, origins, stale, through });
  }

  /** Bundles are handled one after another: each may need an answer. */
  importBoard = (path?: string): Promise<void> => {
    const run = this.importChain.then(() => this.importOne(path));
    this.importChain = run.catch(() => {});
    return run;
  };

  private askImport(kind: ImportAsk["kind"], preview: BundlePreview): Promise<ImportPolicy | null> {
    return new Promise((resolve) => {
      this.set({
        importAsk: {
          kind,
          preview,
          answer: (policy) => {
            this.set({ importAsk: null });
            resolve(policy);
          },
        },
      });
    });
  }

  private async importOne(path?: string) {
    let touched = false;
    try {
      const p = path ?? (await api.pickOpenBundle(this.env.s.pickImport));
      if (!p) return;
      touched = true;
      const preview = await api.previewProfileBundle(p);
      let policy: ImportPolicy = "create_only";
      if (preview.existing) {
        const choice = await this.askImport("conflict", preview);
        if (!choice) return;
        policy = choice;
      }
      const rec = await api.importProfileBundle(p, policy);
      const id = rec.profile.id;
      if (policy === "replace") {
        this.dropResult(id, "front");
        this.dropResult(id, "back");
      }
      touched = false;
      await this.refreshAfterImport(id);
      // Importing over the selected board does not reselect it, so take its mode here.
      if (this.state.boardId === id) this.set({ mode: rec.profile.alignment_mode, live: false });
      this.toast({ message: this.env.s.imported(rec.profile.name), tone: "ok" });
      // A replaced board's unusual settings were listed in the question.
      if (!preview.existing && hiddenSettings(rec.profile).length) {
        await this.askImport("hidden", { ...preview, profile: rec.profile });
      }
    } catch (e) {
      this.toast({ message: this.env.s.importFailed(msg(e)), tone: "error" });
    } finally {
      // A failed import may still have changed something.
      if (touched) await this.refreshAfterImport();
    }
  }

  private async refreshAfterImport(prefer?: string) {
    try {
      await this.refreshBoards(prefer);
    } catch (e) {
      this.toast({ message: this.env.s.loadFailed(msg(e)), tone: "error" });
    }
  }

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
    run: (alive: () => boolean) => Promise<void>,
    ctx?: { path: string; mode: AlignmentMode; scale?: UvcScale; fromLive?: boolean; unattended?: boolean },
  ) {
    const key = resultKey(id, side);
    // Nobody may have read the last error when a capture arrives by itself: keep it listed.
    const earlier = this.state.errors[key];
    if (ctx?.unattended && earlier) this.addFailure(key, earlier);
    const { [key]: _e, ...errors } = this.state.errors;
    if (!this.state.pending[key]) this.bursts.set(key, { total: 0, ok: 0 });
    if (kind !== "align") this.bursts.get(key)!.total++;
    this.set((s) => ({
      errors,
      pending: { ...s.pending, [key]: { count: (s.pending[key]?.count ?? 0) + 1, kind } },
    }));
    this.chain = this.chain.then(async () => {
      let expired = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const timeout = new Promise<never>((_, reject) => {
          timer = setTimeout(() => {
            expired = true;
            reject(new Error(this.env.s.timedOut));
          }, RUN_TIMEOUT_MS);
        });
        await Promise.race([run(() => !expired), timeout]);
        const burst = this.bursts.get(key);
        if (burst && kind !== "align") burst.ok++;
      } catch (e) {
        if (this.state.boards.some((b) => b.profile.id === id)) {
          const message = msg(e);
          const keepsResult = !!this.state.results[key] && kind === "align";
          if (keepsResult) {
            // a failed hand alignment must not wipe the result on screen
            this.toast({ message: this.env.s.manualFailed(message), tone: "error" });
          } else {
            const error: CaptureError = { kind, message, path: ctx?.path, mode: ctx?.mode, fromLive: ctx?.fromLive, scale: ctx?.scale, timedOut: expired };
            if ((this.bursts.get(key)?.total ?? 0) > 1) this.addFailure(key, error);
            this.set((s) => ({ errors: { ...s.errors, [key]: error } }));
          }
        }
      } finally {
        clearTimeout(timer);
        this.set((s) => {
          const cur = s.pending[key];
          if (!cur) return {};
          const { [key]: _x, ...rest } = s.pending;
          return { pending: cur.count > 1 ? { ...rest, [key]: { ...cur, count: cur.count - 1 } } : rest };
        });
        if (!this.state.pending[key]) this.endBurst(key);
      }
    });
  }

  /** A batch with at least one good capture shows that result; the rest stay in the notice. */
  private endBurst(key: string) {
    const burst = this.bursts.get(key);
    this.bursts.delete(key);
    if (!burst || burst.total < 2 || !burst.ok || !this.state.errors[key]) return;
    const { [key]: _e, ...errors } = this.state.errors;
    this.set({ errors });
  }

  private addFailure(key: string, err: CaptureError) {
    if (!err.path || err.kind === "align") return;
    const entry = { id: this.nextFailure++, path: err.path, message: err.message, kind: err.kind, mode: err.mode, scale: err.scale };
    this.set((s) => ({
      failures: { ...s.failures, [key]: [...(s.failures[key] ?? []).filter((f) => f.path !== entry.path), entry] },
    }));
  }

  private removeFailure(key: string, path: string) {
    const list = this.state.failures[key];
    if (!list?.some((f) => f.path === path)) return;
    this.set((s) => ({ failures: { ...s.failures, [key]: list.filter((f) => f.path !== path) } }));
  }

  dismissFailures = (id: string, side: BoardSide) => {
    const { [resultKey(id, side)]: _f, ...failures } = this.state.failures;
    this.set({ failures });
  };

  retryFailure = (id: string, side: BoardSide, failureId: number) => {
    const key = resultKey(id, side);
    const f = this.state.failures[key]?.find((x) => x.id === failureId);
    if (!f) return;
    if (!this.canRetry(f.kind, id, side)) return;
    this.removeFailure(key, f.path);
    this.inspectPath(f.path, { mode: f.mode, scale: f.scale, target: { boardId: id, side } });
  };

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

  private fileResult(res: InspectionPayload, fallbackId: string, fallbackSide: BoardSide, origin?: ResultOrigin) {
    const id = res.report.profile_id || fallbackId;
    const side = res.report.side || fallbackSide;
    // The board may have been deleted while this ran.
    if (!this.state.boards.some((b) => b.profile.id === id)) return;
    const key = resultKey(id, side);
    const { [id]: _t, ...through } = this.state.through;
    const { [key]: _e, ...errors } = this.state.errors;
    // The settings may have been saved while this ran.
    const now = this.state.boards.find((b) => b.profile.id === id)!.profile;
    const stale = !!origin && affectsAnalysis(origin.profile, now);
    this.set((s) => ({
      results: { ...s.results, [key]: res },
      origins: origin ? { ...s.origins, [key]: origin } : s.origins,
      stale: { ...s.stale, [key]: stale },
      errors,
      through,
    }));
    if (origin) this.removeFailure(key, origin.path);
    void this.loadHistory(id);
    const other = this.state.results[resultKey(id, otherSide(side))];
    if (!other || stale || this.state.stale[resultKey(id, otherSide(side))]) return;
    const [front, back] = side === "front" ? [res, other] : [other, res];
    api
      .correlateSides(front.report, back.report)
      .then((m) => {
        const r = this.state.results;
        const st = this.state.stale;
        if (r[key] === res && r[resultKey(id, otherSide(side))] === other && !st[key] && !st[resultKey(id, otherSide(side))]) {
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
   * video capture, remembered when it becomes the reference. `opts.target` is the board and side
   * the capture was taken for, which may no longer be the ones on screen.
   */
  inspectPath = (
    path: string,
    opts?: { mode?: AlignmentMode; scale?: UvcScale; allowPoorMatch?: boolean; target?: CaptureTarget; unattended?: boolean },
  ) => {
    const target = opts?.target;
    const rec = target ? (this.state.boards.find((b) => b.profile.id === target.boardId) ?? null) : this.current;
    if (!rec) {
      this.toast({ message: target ? this.env.s.targetDeleted(fileName(path)) : this.env.s.addBoardFirst, tone: "error" });
      return;
    }
    const side = target?.side ?? this.state.side;
    const id = rec.profile.id;
    const onScreen = id === this.state.boardId && side === this.state.side;
    const mode = opts?.mode ?? (id === this.state.boardId ? this.state.mode : rec.profile.alignment_mode);
    const fromLive = onScreen && this.state.live;
    if (fromLive) this.set({ live: false });
    const allowPoorMatch = !!opts?.allowPoorMatch;
    const inspect = async (alive: () => boolean) => {
      // the settings this run is about to use
      const profile = (this.state.boards.find((b) => b.profile.id === id) ?? rec).profile;
      const res = await api.runInspectionFromPath(id, side, mode, path, opts?.allowPoorMatch);
      if (alive()) this.fileResult(res, id, side, { path, mode, allowPoorMatch, profile });
    };
    const ctx = { path, mode, scale: opts?.scale, fromLive, unattended: !!(target || opts?.unattended) };
    const asReference = !hasReference(rec, side);
    if (!onScreen) {
      const sideName = side === "front" ? this.env.s.sideFront : this.env.s.sideBack;
      const filed = asReference ? this.env.s.filedAsReference : this.env.s.filed;
      this.toast({
        message: filed(rec.profile.name, sideName),
        tone: "info",
        action: {
          label: this.env.s.goThere,
          onClick: () => {
            if (this.state.boardId !== id) this.selectBoard(id);
            this.setSide(side);
          },
        },
      });
    }
    if (!asReference) {
      this.enqueue(id, side, "inspect", inspect, ctx);
      return;
    }
    this.enqueue(
      id,
      side,
      "reference",
      async (alive) => {
        // An earlier file in the queue may have become the reference: never overwrite it.
        if (hasReference(this.state.boards.find((b) => b.profile.id === id), side)) return inspect(alive);
        const g = await api.uploadGoldenFromPath(id, side, path);
        if (opts?.scale) {
          const refFile = side === "front" ? g.record.golden_front_file : g.record.golden_back_file;
          rememberReferenceScale(id, side, refFile, opts.scale);
        }
        if (!alive()) {
          // Too late to report, but the reference did change: nothing made with the old one may
          // stay, and retrying this file would now compare it with itself.
          const later = this.state.errors[resultKey(id, side)];
          this.dropResult(id, side);
          this.removeFailure(resultKey(id, side), path);
          if (later && later.path !== path) this.set((s) => ({ errors: { ...s.errors, [resultKey(id, side)]: later } }));
          void this.refreshBoards().catch(() => {});
          return;
        }
        this.dropResult(id, side);
        this.removeFailure(resultKey(id, side), path);
        this.set((s) => ({ boards: s.boards.map((b) => (b.profile.id === id ? g.record : b)) }));
        this.toast({ message: this.env.s.referenceSaved(side === "front" ? this.env.s.sideFront : this.env.s.sideBack), tone: "ok" });
      },
      ctx,
    );
  };

  /** Runs the capture that just failed to align again, in Stand mode. */
  retryInStand = (id: string, side: BoardSide) => {
    const err = this.state.errors[resultKey(id, side)];
    if (!err?.path || this.state.boardId !== id || this.state.side !== side) return;
    this.inspectPath(err.path, { mode: "fixed" });
  };

  /** Runs the capture that just failed once more, the same way. */
  retryCapture = (id: string, side: BoardSide) => {
    const err = this.state.errors[resultKey(id, side)];
    if (!err?.path || this.state.boardId !== id || this.state.side !== side) return;
    if (!this.canRetry(err.kind, id, side)) return;
    this.inspectPath(err.path, { mode: err.mode, scale: err.scale });
  };

  /** An inspection must not turn into a new reference because the old one went away. */
  private canRetry(kind: BusyKind, id: string, side: BoardSide): boolean {
    if (kind !== "inspect" || hasReference(this.state.boards.find((b) => b.profile.id === id), side)) return true;
    this.toast({ message: this.env.s.noReferenceNow, tone: "error" });
    return false;
  }

  /** Inspects the file behind an out-of-date result again, with the current settings. */
  reinspect = (id: string, side: BoardSide) => {
    const key = resultKey(id, side);
    const origin = this.state.origins[key];
    if (!origin || this.state.pending[key]) return;
    if (!hasReference(this.state.boards.find((b) => b.profile.id === id), side)) {
      this.toast({ message: this.env.s.noReferenceNow, tone: "error" });
      return;
    }
    this.inspectPath(origin.path, { mode: origin.mode, allowPoorMatch: origin.allowPoorMatch, target: { boardId: id, side } });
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

  /** Corners apply to the result they were marked on, or to nothing. */
  runManual = (shown: ShownResult, uut: [number, number][], gold: [number, number][]) => {
    const { boardId: id, side, inspectionId } = shown;
    const key = resultKey(id, side);
    const same = () => this.state.results[key]?.inspection_id === inspectionId && !this.state.stale[key];
    if (!same()) {
      this.toast({ message: this.env.s.manualReplaced, tone: "error" });
      return;
    }
    this.enqueue(id, side, "align", async (alive) => {
      // a capture queued earlier may have replaced it meanwhile
      if (!same()) {
        this.toast({ message: this.env.s.manualReplaced, tone: "error" });
        return;
      }
      const origin = this.state.origins[key];
      const res = await api.runManualAlignment(inspectionId, id, side, uut, gold);
      if (alive()) this.fileResult(res, id, side, origin);
    });
  };

  exportReport = async () => {
    const rec = this.current;
    const { side } = this.state;
    if (!rec) return;
    const key = resultKey(rec.profile.id, side);
    const shown = this.state.results[key];
    if (!shown || this.state.stale[key]) return;
    const current = () => this.state.results[key]?.inspection_id === shown.inspection_id && !this.state.stale[key];
    try {
      const dir = await api.pickDirectory(this.env.s.pickReport);
      if (!dir) return;
      try {
        const out = await api.exportHtmlReport(shown.inspection_id, rec.profile.id, side, dir);
        this.toast({ message: this.env.s.reportSaved(out), tone: "ok" });
      } catch (e) {
        this.toast({ message: current() ? this.env.s.reportFailed(msg(e)) : this.env.s.reportGone, tone: "error" });
      }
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

  /** `flir-watch-stopped`: the screen must not go on saying "Watching". */
  onWatchStopped = (ev: WatchStoppedEvent) => {
    const dir = this.state.watchDir;
    if (!dir || !samePath(dir, ev.path)) return;
    this.set({ watchDir: null });
    this.toast({
      tone: "error",
      message: this.env.s.watchStopped(folderTail(dir), ev.message),
      action: { label: this.env.s.watchAgain, onClick: () => void this.startWatch(dir) },
    });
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
    this.inspectPath(path, { unattended: true });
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

  // ---- restart for an update -------------------------------------------------------------
  /** Stops watching the folder, waits for the captures being inspected and says what is open. */
  suspend = async (): Promise<Resume> => {
    const { watchDir } = this.state;
    if (watchDir) await this.stopWatch();
    let seen: Promise<void>;
    do {
      seen = this.chain;
      await seen;
    } while (seen !== this.chain);
    // A failed capture on screen can be retried from the list later.
    for (const [key, error] of Object.entries(this.state.errors)) this.addFailure(key, error);
    const { boardId, side, mode, live, warm, failures, results, origins, stale } = this.state;
    const captures = (["front", "back"] as const).flatMap((of) => {
      const key = resultKey(boardId ?? "", of);
      const origin = origins[key];
      // Corners marked by hand cannot be repeated; that result is in the history.
      if (!results[key] || !origin || stale[key] || results[key].report.alignment.method === "manual") return [];
      return [{ side: of, path: origin.path, mode: origin.mode, allowPoorMatch: origin.allowPoorMatch }];
    });
    return { boardId, side, mode, live, watchDir, warm, failures, captures };
  };

  /** Reopens what `suspend` returned. Results are made again from their captures, so everything
   *  that can be done with a result still can. */
  resume = (before: unknown) => {
    if (!before || typeof before !== "object") return;
    const r = before as Partial<Resume>;
    const known = (key: string) => this.state.boards.some((b) => key.startsWith(`${b.profile.id}|`));
    const failures = Object.entries(r.failures ?? {}).filter(([key]) => known(key));
    this.set({
      failures: Object.fromEntries(failures.map(([key, list]) => [key, list.map((f) => ({ ...f, id: this.nextFailure++ }))])),
    });
    const rec = this.state.boards.find((b) => b.profile.id === r.boardId);
    if (rec) {
      this.selectBoard(rec.profile.id);
      for (const c of r.captures ?? []) {
        // Without a reference the capture would become one.
        if (!hasReference(rec, c.side)) continue;
        this.set({ side: c.side });
        this.inspectPath(c.path, { mode: c.mode, allowPoorMatch: c.allowPoorMatch });
      }
      this.set({ side: r.side ?? "front", mode: r.mode ?? rec.profile.alignment_mode });
      if (r.live) this.setLive(true);
    }
    if (r.watchDir) void this.startWatch(r.watchDir);
    if (r.warm) {
      this.set({ warm: r.warm });
      this.warmTimer = setTimeout(this.checkWarm, Math.max(0, r.warm.deadline - Date.now()) + 50);
    }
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
