import type { AnomalyThresholds, BoardProfile } from "../../types";
import { blankProfile } from "./draft";

export interface Limit {
  min: number;
  max: number;
  integer?: boolean;
  /** Stored below zero; a value typed without the minus means the same. */
  negative?: boolean;
}

const HOT: Limit = { min: 0.1, max: 200 };
const COLD: Limit = { min: -200, max: -0.1, negative: true };

export const LIMITS = {
  hot: HOT,
  cold: COLD,
  // The core refuses 0: everything would be an alarm.
  alarm: { min: 1, max: 500 },
  spot: { min: 1, max: 200, integer: true },
  tolerance: { min: 0, max: 16, integer: true },
  emissivity: { min: 0.05, max: 1 },
} satisfies Record<string, Limit>;

function read(raw: string, limit: Limit): number | null {
  if (!/\d/.test(raw)) return null;
  let n = Number(raw.replace(",", "."));
  if (!Number.isFinite(n)) return null;
  if (limit.negative) n = -Math.abs(n);
  return limit.integer ? Math.round(n) : n;
}

/** The value typed so far, or null while it is not (yet) a value within the limits. */
export function parseLimit(raw: string, limit: Limit): number | null {
  const n = read(raw, limit);
  return n !== null && n >= limit.min && n <= limit.max ? n : null;
}

/** What a finished entry becomes: the nearest allowed value, or null when it holds no number. */
export function settleLimit(raw: string, limit: Limit): number | null {
  const n = read(raw, limit);
  return n === null ? null : Math.min(limit.max, Math.max(limit.min, n));
}

export type End = "hot" | "cold";
/** The absolute limits as stored or as typed, which a raised main limit is measured against. */
export type AbsoluteBase = Record<End, number>;

export const absoluteBase = (t: AnomalyThresholds): AbsoluteBase => ({ hot: t.hot_abs_delta_c, cold: t.cold_abs_delta_c });

/**
 * Sets the Hot or Cold threshold. A spot is flagged when it passes either that or the absolute
 * limit, so the absolute one moves out with it; it returns when the threshold is lowered again.
 */
export function setMainLimit(t: AnomalyThresholds, end: End, value: number, base: AbsoluteBase): AnomalyThresholds {
  return end === "hot"
    ? { ...t, hot_rel_delta_c: value, hot_abs_delta_c: Math.max(base.hot, value) }
    : { ...t, cold_rel_delta_c: value, cold_abs_delta_c: Math.min(base.cold, value) };
}

/** True when the absolute limit is the tighter one, so the threshold shown does not decide. */
export function absoluteDecides(t: AnomalyThresholds, end: End): boolean {
  return end === "hot" ? t.hot_abs_delta_c < t.hot_rel_delta_c : t.cold_abs_delta_c > t.cold_rel_delta_c;
}

/** Whether any setting of "Advanced limits" differs from a new board's. */
export function hasAdvancedChanges(p: BoardProfile): boolean {
  const d = blankProfile().thresholds;
  const t = p.thresholds;
  const differs = (a: number, b: number) => Math.abs(a - b) > 1e-4;
  return (
    p.emissivity_override !== null ||
    differs(t.hot_abs_delta_c, d.hot_abs_delta_c) ||
    differs(t.cold_abs_delta_c, d.cold_abs_delta_c) ||
    differs(t.max_temp_alarm_c, d.max_temp_alarm_c) ||
    differs(t.min_blob_pixels, d.min_blob_pixels) ||
    differs(t.spatial_tolerance_px, d.spatial_tolerance_px)
  );
}
