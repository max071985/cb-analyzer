/**
 * The smallest clipped area worth a warning, in pixels of the 160x120 thermal grid (the sampling
 * grid of the preview, and the size of a calibrated video capture). A part of 4x4 thermal pixels
 * that does not sit exactly on the grid still fills a 3x3 block; a lone noisy pixel does not.
 */
export const CLIP_SPOT_PX = 9;

/** The same HUD areas as `is_c5_hud_pixel` in `cb-core/src/uvc.rs`, in fractions of the frame. */
export function isHudPixel(nx: number, ny: number): boolean {
  return nx < 0.145 || (nx > 0.79 && ny < 0.12) || (nx > 0.81 && ny > 0.85);
}

/** Size of the largest 8-connected group of set pixels. */
export function largestArea(mask: Uint8Array, w: number): number {
  const seen = new Uint8Array(mask.length);
  const stack: number[] = [];
  let best = 0;
  for (let start = 0; start < mask.length; start++) {
    if (!mask[start] || seen[start]) continue;
    seen[start] = 1;
    stack.push(start);
    let size = 0;
    while (stack.length) {
      const i = stack.pop()!;
      size++;
      const x = i % w;
      for (let dy = -1; dy <= 1; dy++) {
        for (let dx = -1; dx <= 1; dx++) {
          if (x + dx < 0 || x + dx >= w) continue;
          const n = i + dy * w + dx;
          if (n >= 0 && n < mask.length && mask[n] && !seen[n]) {
            seen[n] = 1;
            stack.push(n);
          }
        }
      }
    }
    best = Math.max(best, size);
  }
  return best;
}

/** Pixels of a w×h capture that carry a temperature: all but the masked HUD areas. */
export function scalePixels(w: number, h: number, maskHud: boolean): number {
  if (!maskHud) return w * h;
  let n = 0;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) if (!isHudPixel((x + 0.5) / w, (y + 0.5) / h)) n++;
  }
  return n;
}

export interface CaptureClip {
  end: "high" | "low";
  /** Under the whole-picture share that the old warning names. */
  small: boolean;
  pct: number;
}

/** What to warn about after a capture, from the share of its pixels at each end of the scale. */
export function captureClipping(
  highPct: number,
  lowPct: number,
  pixels: number,
  largePct: number,
): CaptureClip[] {
  const found: CaptureClip[] = [];
  const add = (end: "high" | "low", pct: number) => {
    // Rounded: the backend's percentage is an f32, so 9 pixels can come back as 8.9999.
    if (Math.round((pct / 100) * pixels) >= CLIP_SPOT_PX) found.push({ end, small: pct <= largePct, pct });
  };
  add("high", highPct);
  add("low", lowPct);
  return found;
}
