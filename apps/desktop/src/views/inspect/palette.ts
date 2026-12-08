/**
 * DATA COLOURS: not theme colours, never themed.
 * These are the stops of the fixed scientific palettes the Rust side paints the thermal and
 * difference images with: `ironbow_lut` and `diverging_lut` in crates/cb-core/src/render.rs.
 * The legend samples the same stops so it is truthful. If render.rs changes, change them here.
 */
type Stop = readonly [number, readonly [number, number, number]];

/** ironbow_lut: 0 = t_min, 1 = t_max */
const IRONBOW: Stop[] = [
  [0.0, [10, 8, 45]],
  [0.25, [110, 20, 130]],
  [0.5, [215, 65, 45]],
  [0.75, [250, 180, 30]],
  [1.0, [255, 255, 225]],
];

/** diverging_lut, hot side: 0 = no difference, 1 = +max */
const DIVERGING_HOT: Stop[] = [
  [0.0, [28, 32, 42]],
  [0.5, [235, 75, 35]],
  [1.0, [255, 235, 80]],
];
/** diverging_lut, cold side: 0 = no difference, 1 = -max */
const DIVERGING_COLD: Stop[] = [
  [0.0, [28, 32, 42]],
  [0.5, [35, 145, 245]],
  [1.0, [180, 240, 255]],
];

/** render_delta_image is called with max_abs_c = 20.0 in src-tauri/src/lib.rs */
export const DIFFERENCE_LIMIT_C = 20;

const rgb = (c: readonly number[]) => `rgb(${c[0]} ${c[1]} ${c[2]})`;

export const IRONBOW_GRADIENT = `linear-gradient(to right, ${IRONBOW.map(([p, c]) => `${rgb(c)} ${p * 100}%`).join(", ")})`;

/** Left = cold (-max), middle = 0, right = hot (+max). */
export const DIFFERENCE_GRADIENT = `linear-gradient(to right, ${[
  ...[...DIVERGING_COLD].reverse().map(([p, c]) => `${rgb(c)} ${(1 - p) * 50}%`),
  ...DIVERGING_HOT.slice(1).map(([p, c]) => `${rgb(c)} ${50 + p * 50}%`),
].join(", ")})`;
