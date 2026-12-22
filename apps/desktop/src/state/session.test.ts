import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api";
import type { BoardProfile, BundlePreview, InspectionPayload, ProfileRecord } from "../types";
import { blankProfile } from "../views/boards/draft";
import { resultKey, RUN_TIMEOUT_MS, SessionStore } from "./session";
import { strings, type ShellStrings } from "./strings";
import type { ToastInput } from "../ui";

vi.mock("../api", () => ({
  api: Object.fromEntries(
    [
      "listProfiles",
      "listUnreadableBoards",
      "listInspections",
      "runInspectionFromPath",
      "runManualAlignment",
      "uploadGoldenFromPath",
      "correlateSides",
      "exportHtmlReport",
      "pickDirectory",
      "pickOpenBundle",
      "previewProfileBundle",
      "importProfileBundle",
      "startWatchFolder",
      "stopWatchFolder",
    ].map((n) => [n, vi.fn()]),
  ),
}));

const m = api as unknown as Record<string, ReturnType<typeof vi.fn>>;

const board = (id: string, over: Partial<BoardProfile> = {}, refs = true): ProfileRecord => ({
  profile: { ...blankProfile(), id, name: id.toUpperCase(), ...over },
  golden_front_file: refs ? "f.jpg" : null,
  golden_back_file: refs ? "b.jpg" : null,
  created_at: "0",
  updated_at: "0",
});

let nextId = 1;
const payload = (id: string, side = "front", passed = true) =>
  ({
    inspection_id: `i${nextId++}`,
    report: { profile_id: id, side, anomalies: [], alignment: { passed }, stats: {} },
  }) as unknown as InspectionPayload;

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((a, b) => {
    resolve = a;
    reject = b;
  });
  return { promise, resolve, reject };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

let toasts: ToastInput[];
let store: SessionStore;
let boards: ProfileRecord[];
const key = resultKey("a", "front");

async function setup(list: ProfileRecord[]) {
  boards = list;
  store = new SessionStore();
  toasts = [];
  store.env = { toast: (t) => toasts.push(t), s: strings.en as ShellStrings, installTheme: () => Promise.reject() };
  await store.init();
}

beforeEach(async () => {
  vi.useRealTimers();
  Object.values(m).forEach((f) => f.mockReset());
  m.listProfiles.mockImplementation(async () => boards);
  m.listUnreadableBoards.mockResolvedValue([]);
  m.listInspections.mockResolvedValue([]);
  m.correlateSides.mockResolvedValue([]);
  m.runInspectionFromPath.mockImplementation(async (id: string, side: string, _m: string, path: string) => {
    if (path.includes("bad")) throw new Error("truncated");
    return payload(id, side);
  });
  await setup([board("a"), board("b", { alignment_mode: "fixed" })]);
});

describe("loading boards", () => {
  it("names stored boards that could not be read, and shows the others", async () => {
    m.listUnreadableBoards.mockResolvedValue(["Old PSU", "x1"]);
    await setup([board("a")]);
    expect(store.state.boards).toHaveLength(1);
    expect(toasts.map((t) => t.message)).toEqual([strings.en.unreadableBoards(["Old PSU", "x1"])]);
    expect(toasts[0].message).toContain("Old PSU, x1");
  });
});

describe("results after board settings change", () => {
  const changed = (patch: Partial<BoardProfile>) => ({ ...boards[0], profile: { ...boards[0].profile, ...patch } });

  it("marks the result out of date, refuses export and manual alignment, and inspects again the same way", async () => {
    store.inspectPath("C:\\x\\one.jpg", { mode: "fixed", allowPoorMatch: true });
    await flush();
    const shown = store.state.results[key];
    store.boardSaved(changed({ board_roi: { x: 0, y: 0, w: 1, h: 1 } }));
    expect(store.state.stale[key]).toBe(true);
    expect(store.state.results[key]).toBe(shown);

    await store.exportReport();
    store.runManual({ boardId: "a", side: "front", inspectionId: shown.inspection_id }, [], []);
    await flush();
    expect(m.pickDirectory).not.toHaveBeenCalled();
    expect(m.runManualAlignment).not.toHaveBeenCalled();

    store.reinspect("a", "front");
    await flush();
    expect(m.runInspectionFromPath).toHaveBeenLastCalledWith("a", "front", "fixed", "C:\\x\\one.jpg", true);
    expect(store.state.stale[key]).toBe(false);
  });

  it("leaves the result alone when only name, revision, soak time or mode change", async () => {
    store.inspectPath("one.jpg");
    await flush();
    store.boardSaved(changed({ name: "renamed", revision: "B", soak_time_s: 5, alignment_mode: "fixed" }));
    expect(store.state.stale[key]).toBeFalsy();
  });

  it("marks a result whose settings were saved while it was running", async () => {
    const d = deferred<InspectionPayload>();
    m.runInspectionFromPath.mockReturnValueOnce(d.promise);
    store.inspectPath("one.jpg");
    await flush();
    store.boardSaved(changed({ thresholds: { ...boards[0].profile.thresholds, hot_rel_delta_c: 9 } }));
    d.resolve(payload("a"));
    await flush();
    expect(store.state.stale[key]).toBe(true);
  });
});

describe("manual alignment and export act on the result that was on screen", () => {
  it("does not apply corners to a capture that replaced the result while queued", async () => {
    store.inspectPath("one.jpg");
    await flush();
    const shown = store.state.results[key];
    store.inspectPath("two.jpg");
    store.runManual({ boardId: "a", side: "front", inspectionId: shown.inspection_id }, [], []);
    await flush();
    expect(m.runManualAlignment).not.toHaveBeenCalled();
    expect(toasts.map((t) => t.message)).toContain(strings.en.manualReplaced);
  });

  it("exports the result shown when asked, and says when it is gone", async () => {
    store.inspectPath("one.jpg");
    await flush();
    const shown = store.state.results[key];
    const folder = deferred<string>();
    m.pickDirectory.mockReturnValueOnce(folder.promise);
    m.exportHtmlReport.mockRejectedValueOnce(new Error("unknown inspection"));
    const done = store.exportReport();
    store.inspectPath("two.jpg");
    await flush();
    folder.resolve("C:\\out");
    await done;
    expect(m.exportHtmlReport).toHaveBeenCalledWith(shown.inspection_id, "a", "front", "C:\\out");
    expect(toasts.at(-1)?.message).toBe(strings.en.reportGone);
  });
});

describe("capture target", () => {
  it("files under the target board with its mode, without switching the view", async () => {
    store.inspectPath("one.jpg", { target: { boardId: "b", side: "back" } });
    await flush();
    expect(m.runInspectionFromPath).toHaveBeenCalledWith("b", "back", "fixed", "one.jpg", undefined);
    expect([store.state.boardId, store.state.side]).toEqual(["a", "front"]);
    const toast = toasts.find((t) => t.action?.label === strings.en.goThere);
    expect(toast?.message).toBe(strings.en.filed("B", "back"));
    toast!.action!.onClick();
    expect([store.state.boardId, store.state.side]).toEqual(["b", "back"]);
  });

  it("does nothing when the target board is gone", async () => {
    store.inspectPath("one.jpg", { target: { boardId: "gone", side: "front" } });
    await flush();
    expect(m.runInspectionFromPath).not.toHaveBeenCalled();
    expect(toasts.at(-1)?.message).toBe(strings.en.targetDeleted("one.jpg"));
  });
});

describe("failed captures in a batch", () => {
  const failed = () => (store.state.failures[key] ?? []).map((f) => f.path);

  it.each([
    ["bad.jpg", "good.jpg"],
    ["good.jpg", "bad.jpg"],
  ])("keeps the failure listed and shows the good result (%s first)", async (x, y) => {
    await store.dropPaths([x, y]);
    await flush();
    expect(failed()).toEqual(["bad.jpg"]);
    expect(store.state.results[key]).toBeDefined();
    expect(store.state.errors[key]).toBeUndefined();
  });

  it("shows a single failure on the error screen only", async () => {
    store.inspectPath("bad.jpg");
    await flush();
    expect(store.state.errors[key]?.path).toBe("bad.jpg");
    expect(failed()).toEqual([]);
  });

  it("keeps an unread failure when the watched folder delivers the next capture", async () => {
    store.onFileDetected("bad.jpg");
    await flush();
    store.onFileDetected("good.jpg");
    await flush();
    expect(failed()).toEqual(["bad.jpg"]);
    m.runInspectionFromPath.mockResolvedValueOnce(payload("a"));
    store.retryFailure("a", "front", store.state.failures[key][0].id);
    await flush();
    expect(failed()).toEqual([]);
  });
});

describe("retrying", () => {
  const noFront = () => [{ ...boards[0], golden_front_file: null }, boards[1]];

  it("never turns a listed failed capture into the reference", async () => {
    await store.dropPaths(["good.jpg", "bad.jpg"]);
    await flush();
    boards = noFront();
    await store.refreshBoards();
    store.retryFailure("a", "front", store.state.failures[key][0].id);
    await flush();
    expect(m.uploadGoldenFromPath).not.toHaveBeenCalled();
    expect(store.state.failures[key]).toHaveLength(1);
    expect(toasts.at(-1)?.message).toBe(strings.en.noReferenceNow);
  });

  it("remembers the video scale when a failed reference upload is retried", async () => {
    boards = noFront();
    await store.refreshBoards();
    m.uploadGoldenFromPath.mockRejectedValueOnce(new Error("disk full")).mockResolvedValueOnce({ record: board("a") });
    const scale = { min: 20, max: 60 };
    store.inspectPath("ref.fff", { scale: scale as never });
    await flush();
    expect(store.state.errors[key]).toMatchObject({ kind: "reference", scale });
    const seen = vi.spyOn(store, "inspectPath");
    store.retryCapture("a", "front");
    await flush();
    expect(seen).toHaveBeenCalledWith("ref.fff", { mode: "handheld", scale });
    expect(m.uploadGoldenFromPath).toHaveBeenCalledTimes(2);
    expect(store.state.errors[key]).toBeUndefined();
  });

  it("never turns the capture on the error screen into the reference", async () => {
    store.inspectPath("bad.jpg");
    await flush();
    boards = noFront();
    await store.refreshBoards();
    store.retryCapture("a", "front");
    await flush();
    expect(m.uploadGoldenFromPath).not.toHaveBeenCalled();
    expect(toasts.at(-1)?.message).toBe(strings.en.noReferenceNow);
  });

  it("inspects a capture queued behind the one that became the reference", async () => {
    boards = noFront();
    await store.refreshBoards();
    m.uploadGoldenFromPath.mockResolvedValue({ record: board("a") });
    store.inspectPath("first.jpg");
    store.inspectPath("second.jpg");
    await flush();
    expect(m.uploadGoldenFromPath.mock.calls.map((c) => c[2])).toEqual(["first.jpg"]);
    expect(m.runInspectionFromPath.mock.calls.map((c) => c[3])).toEqual(["second.jpg"]);
  });

  it("forgets the error once a late reference upload has landed", async () => {
    boards = noFront();
    await store.refreshBoards();
    vi.useFakeTimers();
    const late = deferred<{ record: ProfileRecord }>();
    m.uploadGoldenFromPath.mockReturnValueOnce(late.promise);
    store.inspectPath("ref.jpg");
    await vi.advanceTimersByTimeAsync(RUN_TIMEOUT_MS);
    expect(store.state.errors[key]?.path).toBe("ref.jpg");
    late.resolve({ record: board("a") });
    await vi.advanceTimersByTimeAsync(0);
    expect(store.state.errors[key]).toBeUndefined();
  });
});

describe("hung inspection", () => {
  it("lets the queue go on after the time limit and ignores the late answer", async () => {
    vi.useFakeTimers();
    const hung = deferred<InspectionPayload>();
    m.runInspectionFromPath.mockReturnValueOnce(hung.promise);
    store.inspectPath("hung.jpg");
    store.inspectPath("next.jpg", { target: { boardId: "a", side: "back" } });
    await vi.advanceTimersByTimeAsync(RUN_TIMEOUT_MS);
    expect(store.state.errors[key]).toMatchObject({ message: strings.en.timedOut, timedOut: true });
    expect(store.state.results[resultKey("a", "back")]).toBeDefined();
    hung.resolve(payload("a"));
    await vi.advanceTimersByTimeAsync(0);
    expect(store.state.results[key]).toBeUndefined();
    expect(store.state.errors[key]?.message).toBe(strings.en.timedOut);
  });
});

describe("watching stopped by itself", () => {
  it("clears the watched folder and offers to watch again", async () => {
    m.startWatchFolder.mockResolvedValue({ captures_here: 0, other_images_here: 0, subfolders_with_captures: [] });
    await store.startWatch("C:\\Shots");
    store.onWatchStopped({ path: "c:/other", message: "x" });
    expect(store.state.watchDir).toBe("C:\\Shots");
    store.onWatchStopped({ path: "c:/shots/", message: "folder removed" });
    expect(store.state.watchDir).toBeNull();
    toasts.at(-1)!.action!.onClick();
    await flush();
    expect(store.state.watchDir).toBe("C:\\Shots");
  });
});

describe("board import", () => {
  const preview = (existing: ProfileRecord | null): BundlePreview => ({
    profile: existing?.profile ?? board("n").profile,
    has_front: true,
    has_back: false,
    existing,
  });
  const answer = async (p: "replace" | "copy" | null) => {
    await flush();
    expect(store.state.importAsk, "the app should be asking").not.toBeNull();
    store.state.importAsk!.answer(p);
  };

  it("imports a new board without replacing anything", async () => {
    m.previewProfileBundle.mockResolvedValue(preview(null));
    m.importProfileBundle.mockResolvedValue(board("n"));
    await store.importBoard("n.cbprofile");
    expect(m.importProfileBundle).toHaveBeenCalledWith("n.cbprofile", "create_only");
  });

  it("changes nothing when an existing board's question is cancelled", async () => {
    m.previewProfileBundle.mockResolvedValue(preview(boards[0]));
    const done = store.importBoard("a.cbprofile");
    await answer(null);
    await done;
    expect(m.importProfileBundle).not.toHaveBeenCalled();
  });

  it("keeps the results of the existing board when importing a copy", async () => {
    store.inspectPath("one.jpg");
    await flush();
    m.previewProfileBundle.mockResolvedValue(preview(boards[0]));
    m.importProfileBundle.mockResolvedValue(board("a2"));
    const done = store.importBoard("a.cbprofile");
    await answer("copy");
    await done;
    expect(m.importProfileBundle).toHaveBeenCalledWith("a.cbprofile", "copy");
    expect(store.state.results[key]).toBeDefined();
  });

  it("on replace drops the results and takes the imported alignment mode", async () => {
    store.inspectPath("one.jpg");
    await flush();
    const imported = board("a", { alignment_mode: "fixed" });
    m.previewProfileBundle.mockResolvedValue(preview(boards[0]));
    m.importProfileBundle.mockImplementation(async () => {
      boards = [imported, boards[1]];
      return imported;
    });
    const done = store.importBoard("a.cbprofile");
    await answer("replace");
    await done;
    expect(store.state.results[key]).toBeUndefined();
    expect(store.state.mode).toBe("fixed");
  });

  it("marks results stale when a failed replace still changed the settings", async () => {
    store.inspectPath("one.jpg");
    await flush();
    m.previewProfileBundle.mockResolvedValue(preview(boards[0]));
    m.importProfileBundle.mockImplementation(async () => {
      boards = [board("a", { thresholds: { ...blankProfile().thresholds, hot_rel_delta_c: 9 } }), boards[1]];
      throw new Error("half done");
    });
    const done = store.importBoard("a.cbprofile");
    await answer("replace");
    await done;
    expect(store.state.stale[key]).toBe(true);
  });

  it("refreshes the board list after a failed import", async () => {
    m.previewProfileBundle.mockResolvedValue(preview(null));
    m.importProfileBundle.mockRejectedValue(new Error("broken"));
    m.listProfiles.mockClear();
    await store.importBoard("n.cbprofile");
    expect(m.listProfiles).toHaveBeenCalled();
    expect(toasts.at(-1)?.message).toBe(strings.en.importFailed("broken"));
  });

  it("asks about dropped bundles one after another and shows hidden settings", async () => {
    const odd = board("n", { thresholds: { ...blankProfile().thresholds, min_blob_pixels: 999 } });
    m.previewProfileBundle.mockImplementation(async (p: string) => preview(p === "a.cbprofile" ? boards[0] : null));
    m.importProfileBundle.mockResolvedValue(odd);
    const done = store.dropPaths(["a.cbprofile", "n.cbprofile"]);
    await flush();
    expect(m.previewProfileBundle).toHaveBeenCalledTimes(1);
    await answer(null);
    await flush();
    expect(store.state.importAsk?.kind).toBe("hidden");
    await answer(null);
    await done;
    expect(m.previewProfileBundle).toHaveBeenCalledTimes(2);
  });
});

describe("restart for an update", () => {
  /** What the next version gets: the backend stores it as JSON. */
  const restart = async () => {
    const before = JSON.parse(JSON.stringify(await store.suspend()));
    m.runInspectionFromPath.mockClear();
    m.uploadGoldenFromPath.mockClear();
    m.startWatchFolder.mockClear();
    await setup(boards);
    store.resume(before);
    await flush();
    return before;
  };

  beforeEach(async () => {
    m.startWatchFolder.mockResolvedValue({ captures_here: 1, other_images_here: 0, subfolders_with_captures: [] });
    m.stopWatchFolder.mockResolvedValue(undefined);
    await setup([board("a"), board("b")]);
  });

  it("waits for captures still being inspected, also those that arrive meanwhile", async () => {
    const d = deferred<InspectionPayload>();
    m.runInspectionFromPath.mockReturnValueOnce(d.promise);
    store.inspectPath("one.jpg");
    let done = false;
    const suspended = store.suspend().then((r) => ((done = true), r));
    await flush();
    store.inspectPath("two.jpg");
    expect(done).toBe(false);
    d.resolve(payload("a"));
    expect((await suspended).captures).toMatchObject([{ side: "front", path: "two.jpg" }]);
    expect(store.state.pending).toEqual({});
  });

  it("reopens the board, side, mode, results and watched folder", async () => {
    store.selectBoard("b");
    store.inspectPath("front.jpg", { allowPoorMatch: true });
    await flush();
    store.setSide("back");
    store.setMode("fixed");
    store.inspectPath("back.jpg");
    await flush();
    await store.startWatch("C:\\in");
    await restart();
    expect(store.state).toMatchObject({ boardId: "b", side: "back", mode: "fixed", watchDir: "C:\\in" });
    expect(m.runInspectionFromPath.mock.calls).toEqual([
      ["b", "front", "handheld", "front.jpg", true],
      ["b", "back", "fixed", "back.jpg", false],
    ]);
    expect(Object.keys(store.state.results)).toEqual(["b|front", "b|back"]);
    expect(m.startWatchFolder).toHaveBeenCalledWith("C:\\in");
  });

  it("keeps failed captures for a retry", async () => {
    m.runInspectionFromPath.mockRejectedValueOnce(new Error("no match"));
    store.inspectPath("bad.jpg");
    await flush();
    await restart();
    expect(store.state.failures[key]).toMatchObject([{ path: "bad.jpg", message: "no match" }]);
  });

  it("never turns a reopened capture into a reference", async () => {
    store.inspectPath("one.jpg");
    await flush();
    boards = [board("a", {}, false)];
    await restart();
    expect(m.uploadGoldenFromPath).not.toHaveBeenCalled();
    expect(m.runInspectionFromPath).not.toHaveBeenCalled();
  });

  it("ignores what it cannot use", async () => {
    for (const odd of [null, "x", {}, { boardId: "gone", captures: [{ side: "front", path: "x.jpg" }] }]) store.resume(odd);
    await flush();
    expect(store.state).toMatchObject({ boardId: "a", results: {}, failures: {} });
  });
});
