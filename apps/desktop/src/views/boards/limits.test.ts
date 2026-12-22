import { describe, expect, it, vi } from "vitest";
import { blankProfile, newBoardId } from "./draft";
import { absoluteBase, absoluteDecides, hasAdvancedChanges, LIMITS, parseLimit, setMainLimit, settleLimit } from "./limits";

const defaults = () => blankProfile().thresholds;

describe("detection limits", () => {
  it("reads a cold limit typed without a minus as below zero", () => {
    expect(parseLimit("4", LIMITS.cold)).toBe(-4);
    expect(settleLimit("4", LIMITS.cold)).toBe(-4);
    expect(parseLimit("-4,5", LIMITS.cold)).toBe(-4.5);
    expect(parseLimit("0", LIMITS.cold)).toBeNull();
    expect(settleLimit("0", LIMITS.cold)).toBe(-0.1);
  });

  it("keeps entries within the allowed ranges", () => {
    expect(parseLimit("250", LIMITS.hot)).toBeNull();
    expect(settleLimit("250", LIMITS.hot)).toBe(200);
    expect(settleLimit("1000", LIMITS.spot)).toBe(200);
    expect(settleLimit("40", LIMITS.tolerance)).toBe(16);
    expect(settleLimit("0.01", LIMITS.emissivity)).toBe(0.05);
    expect(settleLimit("", LIMITS.emissivity)).toBeNull();
    // the core refuses to save an alarm of 0
    expect(settleLimit("0", LIMITS.alarm)).toBe(1);
  });

  it("raises the absolute limit with the threshold, and only as far as needed", () => {
    const t = defaults();
    const base = absoluteBase(t);
    expect(setMainLimit(t, "hot", 10, base)).toMatchObject({ hot_rel_delta_c: 10, hot_abs_delta_c: 10 });
    expect(setMainLimit(t, "cold", -12, base)).toMatchObject({ cold_rel_delta_c: -12, cold_abs_delta_c: -12 });
    // "45" passes through 4 on the way, and lowering again gives the earlier limit back
    const at45 = setMainLimit(setMainLimit(t, "hot", 4, base), "hot", 45, base);
    expect(at45.hot_abs_delta_c).toBe(45);
    expect(setMainLimit(at45, "hot", 3, base).hot_abs_delta_c).toBe(5);
  });

  it("flags stored settings that differ without changing them", () => {
    const p = blankProfile();
    expect(hasAdvancedChanges(p)).toBe(false);
    expect(hasAdvancedChanges({ ...p, emissivity_override: 0.9 })).toBe(true);
    expect(hasAdvancedChanges({ ...p, thresholds: { ...p.thresholds, min_blob_pixels: 1_000_000 } })).toBe(true);
    expect(absoluteDecides({ ...p.thresholds, hot_rel_delta_c: 30 }, "hot")).toBe(true);
    expect(absoluteDecides(p.thresholds, "hot")).toBe(false);
    expect(absoluteDecides(p.thresholds, "cold")).toBe(false);
  });
});

describe("board ids", () => {
  it("differ even when made in the same millisecond", () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_700_000_000_000);
    const ids = new Set(Array.from({ length: 200 }, newBoardId));
    now.mockRestore();
    expect(ids.size).toBe(200);
    for (const id of ids) expect(id).toMatch(/^board-[a-z0-9-]+$/);
  });
});
