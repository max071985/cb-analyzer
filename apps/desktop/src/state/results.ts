/** Decisions about results, kept free of React and the backend so they can be tested. */
import { blankProfile, roiOf } from "../views/boards/draft";
import type { AnalysisReport, BoardProfile, BoardSide, BoardZone, InspectionPayload, RectNorm, Verdict } from "../types";

/** The part of a board's settings that changes what an analysis would say. */
function analysisKey(p: BoardProfile): string {
  const rect = (r: RectNorm) => [r.x, r.y, r.w, r.h];
  const sorted = (z: unknown[]) => z.map((x) => JSON.stringify(x)).sort();
  const t = p.thresholds;
  return JSON.stringify([
    [t.hot_abs_delta_c, t.hot_rel_delta_c, t.cold_abs_delta_c, t.cold_rel_delta_c, t.max_temp_alarm_c, t.spatial_tolerance_px, t.min_blob_pixels],
    rect(roiOf(p, "front")),
    rect(roiOf(p, "back")),
    sorted(p.exclusion_zones.map((z: BoardZone) => [z.side, rect(z.rect)])),
    // component names appear in the findings and the report
    sorted(p.functional_zones.map((z) => [z.side, rect(z.rect), z.name, z.component_class])),
    p.emissivity_override,
    p.parallax_offset,
  ]);
}

export const affectsAnalysis = (before: BoardProfile, after: BoardProfile) => analysisKey(before) !== analysisKey(after);

/** Reports saved before 0.4 carry no verdict. */
export function verdictOf(report: AnalysisReport): Verdict {
  if (report.verdict) return report.verdict;
  if (!report.alignment.passed) return "weak";
  return report.anomalies.length ? "suspects" : "clear";
}

/** Percent of the board area left out of this capture, or null when there is no coverage warning. */
export function clippedPct(report: AnalysisReport): number | null {
  const s = report.stats;
  const total = s.total_roi_pixels ?? 0;
  if (!s.roi_coverage_warning || total <= 0) return null;
  return Math.min(100, Math.max(1, Math.round(((total - s.valid_roi_pixels) / total) * 100)));
}

/** True when part of the board was not compared, so "nothing found" only covers the rest. */
export function partlyChecked(report: AnalysisReport): boolean {
  return !!report.stats.roi_coverage_warning || !!report.notices?.some((n) => n.kind === "reference_gap");
}

/** Whether thermal pixel (px, py) took part in the comparison: the same pixel-centre rule the
 *  analysis uses for the board area and the masks. */
export function pixelChecked(
  px: number,
  py: number,
  width: number,
  height: number,
  uut: number | null | undefined,
  gold: number | null | undefined,
  profile: BoardProfile,
  side: BoardSide,
): boolean {
  if (typeof uut !== "number" || typeof gold !== "number") return false;
  const nx = (px + 0.5) / width;
  const ny = (py + 0.5) / height;
  const inside = (r: RectNorm) => nx >= r.x && nx <= r.x + r.w && ny >= r.y && ny <= r.y + r.h;
  return inside(roiOf(profile, side)) && !profile.exclusion_zones.some((z) => z.side === side && inside(z.rect));
}

export type HiddenSetting =
  | "min_blob_pixels"
  | "hot_abs_delta_c"
  | "cold_abs_delta_c"
  | "max_temp_alarm_c"
  | "spatial_tolerance_px"
  | "emissivity_override";

/** Settings the board editor keeps under "Advanced limits", where they differ from a new board's. */
export function hiddenSettings(p: BoardProfile): { key: HiddenSetting; value: number }[] {
  const def = blankProfile().thresholds;
  const out: { key: HiddenSetting; value: number }[] = (
    ["min_blob_pixels", "hot_abs_delta_c", "cold_abs_delta_c", "max_temp_alarm_c", "spatial_tolerance_px"] as const
  )
    .filter((k) => Math.abs(p.thresholds[k] - def[k]) > 1e-4)
    .map((key) => ({ key, value: p.thresholds[key] }));
  if (p.emissivity_override != null) out.push({ key: "emissivity_override", value: p.emissivity_override });
  return out;
}

/** Corners are marked on the capture as taken; the aligned picture would be warped twice. */
export const alignPictures = (p: InspectionPayload) => ({ captureUrl: p.uut_raw_fov_rgb_url, referenceUrl: p.golden_fov_rgb_url });

export const fileName = (path: string) => path.split(/[\\/]+/).filter(Boolean).pop() || path;

/** Same folder, however the path was written (Windows paths ignore case). */
export function samePath(a: string, b: string): boolean {
  const norm = (p: string) => p.replace(/[\\/]+/g, "/").replace(/\/$/, "").toLowerCase();
  return norm(a) === norm(b);
}
