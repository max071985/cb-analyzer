import type { BoardProfile, BoardSide, BoardZone, ProfileRecord, RectNorm } from "../../types";

export const MIN_SIZE = 0.02;

export type Tool = "select" | "roi" | "zone" | "mask";
export type ZoneKey = "roi" | `zone:${string}` | `mask:${string}`;
export type Corner = "nw" | "ne" | "sw" | "se";

export const clamp01 = (n: number) => Math.min(1, Math.max(0, n));

let counter = 0;
/** Unique even within the same millisecond. */
export function newZoneId(prefix: "zone" | "mask"): string {
  counter += 1;
  return `${prefix}-${Date.now().toString(36)}-${counter.toString(36)}${Math.random().toString(36).slice(2, 5)}`;
}

/** The random part matters: an import matches boards by this ID. */
export function newBoardId(): string {
  const random = crypto.getRandomValues(new Uint32Array(2));
  return `board-${Date.now().toString(36)}-${Array.from(random, (n) => n.toString(36)).join("")}`;
}

export function blankProfile(): BoardProfile {
  return {
    id: newBoardId(),
    name: "",
    revision: "",
    alignment_mode: "handheld",
    soak_time_s: 60,
    expected_voltage_v: null,
    current_limit_a: null,
    emissivity_override: null,
    parallax_offset: [0, 0],
    board_roi: { x: 0.08, y: 0.18, w: 0.84, h: 0.66 },
    exclusion_zones: [],
    functional_zones: [],
    thresholds: {
      hot_abs_delta_c: 5.0,
      hot_rel_delta_c: 4.5,
      cold_abs_delta_c: -5.0,
      cold_rel_delta_c: -4.5,
      max_temp_alarm_c: 80.0,
      spatial_tolerance_px: 1,
      min_blob_pixels: 4,
    },
  };
}

/** What is sent to the backend: the draft with a trimmed name and revision. */
export function toSave(p: BoardProfile): BoardProfile {
  const { board_roi_back: back, ...rest } = p;
  const own = back && !sameRect(back, p.board_roi) ? { board_roi_back: back } : {};
  return { ...rest, ...own, name: p.name.trim(), revision: p.revision.trim() };
}

const sameRect = (a: RectNorm, b: RectNorm) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;

/** The board area inspected on a side: the back uses the front's until it has its own. */
export function roiOf(p: BoardProfile, side: BoardSide): RectNorm {
  return (side === "back" && p.board_roi_back) || p.board_roi;
}

/**
 * Changes one side's board area. A back that is in use keeps the area it had when the front's
 * changes; one without a reference goes on following the front.
 */
export function setRoi(p: BoardProfile, side: BoardSide, rect: RectNorm, backInUse: boolean): BoardProfile {
  if (side === "back") return { ...p, board_roi_back: rect };
  return { ...p, board_roi: rect, board_roi_back: p.board_roi_back ?? (backInUse ? p.board_roi : null) };
}

export function snapshot(p: BoardProfile): string {
  return JSON.stringify(toSave(p));
}

export function keyOf(kind: "roi" | "zone" | "mask", id?: string): ZoneKey {
  return kind === "roi" ? "roi" : (`${kind}:${id}` as ZoneKey);
}

/** Moves a component or an ignored area; the board area goes through `setRoi`. */
export function setRect(p: BoardProfile, key: Exclude<ZoneKey, "roi">, rect: RectNorm): BoardProfile {
  const id = key.slice(5);
  const patch = (z: BoardZone) => (z.id === id ? { ...z, rect } : z);
  return key.startsWith("zone:")
    ? { ...p, functional_zones: p.functional_zones.map(patch) }
    : { ...p, exclusion_zones: p.exclusion_zones.map(patch) };
}

export function rectFromPoints(ax: number, ay: number, bx: number, by: number): RectNorm {
  return { x: Math.min(ax, bx), y: Math.min(ay, by), w: Math.abs(bx - ax), h: Math.abs(by - ay) };
}

export function isBigEnough(r: RectNorm): boolean {
  return r.w >= MIN_SIZE && r.h >= MIN_SIZE;
}

/** Moves a rectangle by (dx, dy), keeping it inside the image. */
export function moveRect(r: RectNorm, dx: number, dy: number): RectNorm {
  return {
    ...r,
    x: Math.min(1 - r.w, Math.max(0, r.x + dx)),
    y: Math.min(1 - r.h, Math.max(0, r.y + dy)),
  };
}

/** The moving coordinate, at least MIN_SIZE away from the fixed one and inside 0..1. */
function span(fixed: number, moving: number): [number, number] {
  let m = clamp01(moving);
  const dir = m >= fixed ? 1 : -1;
  if (Math.abs(m - fixed) < MIN_SIZE) {
    m = fixed + dir * MIN_SIZE;
    if (m > 1 || m < 0) m = fixed - dir * MIN_SIZE;
  }
  return m < fixed ? [m, fixed] : [fixed, m];
}

/** Drags one corner to (px, py); the opposite corner stays where it is. */
export function resizeRect(start: RectNorm, corner: Corner, px: number, py: number): RectNorm {
  const fx = corner.endsWith("w") ? start.x + start.w : start.x;
  const fy = corner.startsWith("n") ? start.y + start.h : start.y;
  const [x0, x1] = span(fx, px);
  const [y0, y1] = span(fy, py);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

export function cornerPoint(r: RectNorm, c: Corner): [number, number] {
  return [c.endsWith("w") ? r.x : r.x + r.w, c.startsWith("n") ? r.y : r.y + r.h];
}

export type RefFiles = Record<BoardSide, string | null>;
export function refFilesOf(rec: ProfileRecord | null): RefFiles {
  return { front: rec?.golden_front_file ?? null, back: rec?.golden_back_file ?? null };
}
