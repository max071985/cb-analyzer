import { describe, expect, it } from "vitest";
import type { AnalysisReport } from "../types";
import { blankProfile } from "../views/boards/draft";
import { affectsAnalysis, clippedPct, hiddenSettings, partlyChecked, pixelChecked, verdictOf } from "./results";

const report = (over: object) =>
  ({ anomalies: [], alignment: { passed: true }, stats: { valid_roi_pixels: 100 }, ...over }) as unknown as AnalysisReport;

describe("verdictOf", () => {
  it("prefers the report's verdict", () => {
    expect(verdictOf(report({ verdict: "not_checked" }))).toBe("not_checked");
  });
  it("derives it for reports saved before verdicts", () => {
    expect(verdictOf(report({ alignment: { passed: false } }))).toBe("weak");
    expect(verdictOf(report({ anomalies: [{}] }))).toBe("suspects");
    expect(verdictOf(report({}))).toBe("clear");
  });
});

describe("partial checks", () => {
  it("counts a coverage warning or a gap in the reference, and nothing else", () => {
    expect(partlyChecked(report({}))).toBe(false);
    expect(partlyChecked(report({ notices: [{ kind: "board_not_verified" }] }))).toBe(false);
    expect(partlyChecked(report({ notices: [{ kind: "reference_gap", pct: 3 }] }))).toBe(true);
    expect(partlyChecked(report({ stats: { roi_coverage_warning: "x" } }))).toBe(true);
  });
  it("never rounds a warned gap down to nothing", () => {
    const stats = { roi_coverage_warning: "x", total_roi_pixels: 1000, valid_roi_pixels: 999 };
    expect(clippedPct(report({ stats }))).toBe(1);
  });
});

describe("pixelChecked", () => {
  const profile = {
    ...blankProfile(),
    board_roi: { x: 0.2, y: 0.2, w: 0.6, h: 0.6 },
    exclusion_zones: [{ id: "m", name: "", side: "front" as const, rect: { x: 0.4, y: 0.4, w: 0.2, h: 0.2 }, component_class: null, notes: null }],
  };
  const at = (x: number, y: number, u: number | null = 1, g: number | null = 1, side: "front" | "back" = "front") =>
    pixelChecked(x, y, 10, 10, u, g, profile, side);

  it("is false without a temperature, outside the board area or under a mask on this side", () => {
    expect(at(2, 2)).toBe(true);
    expect(at(2, 2, null)).toBe(false);
    expect(at(2, 2, 1, null)).toBe(false);
    expect(at(1, 2)).toBe(false);
    expect(at(4, 4)).toBe(false);
    expect(at(4, 4, 1, 1, "back")).toBe(true);
  });

  it("goes by the middle of the pixel, as the analysis does", () => {
    const half = { ...profile, board_roi: { x: 0.24, y: 0.24, w: 0.5, h: 0.5 }, exclusion_zones: [] };
    const inside = (x: number, y: number) => pixelChecked(x, y, 10, 10, 1, 1, half, "front");
    // its corner is outside the area, its middle inside; at the far edge the other way round
    expect([inside(2, 2), inside(7, 7)]).toEqual([true, false]);
  });
});

describe("settings", () => {
  const p = blankProfile();
  it("reports only the advanced limits that differ from a new board", () => {
    expect(hiddenSettings(p)).toEqual([]);
    expect(
      hiddenSettings({ ...p, emissivity_override: 0.5, thresholds: { ...p.thresholds, hot_rel_delta_c: 9, max_temp_alarm_c: 500 } }),
    ).toEqual([
      { key: "max_temp_alarm_c", value: 500 },
      { key: "emissivity_override", value: 0.5 },
    ]);
  });
  it("treats every analysis setting as a change", () => {
    const rect = { x: 0, y: 0, w: 0.1, h: 0.1 };
    const zone = { id: "z", name: "U1", side: "front" as const, rect, component_class: null, notes: null };
    for (const patch of [
      { thresholds: { ...p.thresholds, min_blob_pixels: 5 } },
      { board_roi: rect },
      { exclusion_zones: [zone] },
      { functional_zones: [zone] },
      { emissivity_override: 0.9 },
      { parallax_offset: [1, 0] as [number, number] },
    ]) {
      expect(affectsAnalysis(p, { ...p, ...patch }), JSON.stringify(patch)).toBe(true);
    }
    expect(affectsAnalysis(p, { ...p, name: "n", revision: "r", soak_time_s: 1, current_limit_a: 2 })).toBe(false);
  });
});
