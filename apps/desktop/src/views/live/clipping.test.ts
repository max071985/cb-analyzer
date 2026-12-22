import { describe, expect, it } from "vitest";
import { captureClipping, CLIP_SPOT_PX, scalePixels } from "./clipping";
import { clipFinding, measureFrame } from "./usePreflight";

const W = 160;
const H = 120;

/** A mid-grey frame with rectangles painted on it. */
function frame(...rects: [x: number, y: number, w: number, h: number, value: number][]) {
  const data = new Uint8ClampedArray(W * H * 4).fill(120);
  for (const [x0, y0, w, h, v] of rects) {
    for (let y = y0; y < y0 + h; y++) {
      for (let x = x0; x < x0 + w; x++) data.fill(v, (y * W + x) * 4, (y * W + x) * 4 + 3);
    }
  }
  return data;
}
const find = (data: Uint8ClampedArray, maskHud = true) => clipFinding(measureFrame(data, W, H, maskHud));

describe("clipping before a capture", () => {
  it("warns for a small hot part far under the old 3 % threshold", () => {
    expect(find(frame([80, 60, 3, 3, 255]))).toEqual({ end: "high", spot: true, pct: 0 });
    expect(find(frame([80, 60, 4, 4, 0]))).toEqual({ end: "low", spot: true, pct: 0 });
  });
  it("sees a part outside the colour check region", () => {
    expect(find(frame([150, 60, 3, 3, 255]))?.end).toBe("high");
  });
  it("ignores a lone pixel, scattered noise and the HUD", () => {
    expect(find(frame([80, 60, 1, 1, 255]))).toBeNull();
    const specks = Array.from({ length: 40 }, (_, i): [number, number, number, number, number] => [
      40 + (i % 20) * 4,
      30 + Math.floor(i / 20) * 4,
      1,
      1,
      255,
    ]);
    expect(find(frame(...specks))).toBeNull();
    expect(find(frame([0, 20, 20, 60, 255], [135, 0, 25, 12, 255], [140, 108, 20, 12, 255]))).toBeNull();
  });
  it("counts the HUD areas when the HUD mask is off, as the backend does", () => {
    expect(find(frame([0, 20, 4, 4, 255]), false)?.end).toBe("high");
  });
  it("keeps naming the share when a lot is clipped", () => {
    expect(find(frame([60, 40, 40, 30, 255]))).toMatchObject({ end: "high", spot: false });
  });
});

describe("clipping after a capture", () => {
  const pixels = W * H;
  const pct = (n: number) => (n / pixels) * 100;

  it("warns from the size of a small component", () => {
    expect(captureClipping(pct(CLIP_SPOT_PX), 0, pixels, 2)).toEqual([
      { end: "high", small: true, pct: pct(CLIP_SPOT_PX) },
    ]);
    expect(captureClipping(pct(CLIP_SPOT_PX - 1), pct(1), pixels, 2)).toEqual([]);
  });
  it("counts in the pixels the percentage was taken of", () => {
    const masked = scalePixels(W, H, true);
    expect(masked).toBeLessThan(scalePixels(W, H, false));
    const of = (n: number) => Math.fround(Math.fround(n / masked) * 100);
    expect(captureClipping(of(8), 0, masked, 2)).toEqual([]);
    expect(captureClipping(of(9), 0, masked, 2)).toHaveLength(1);
    // f32 arithmetic in the backend lands just under 9 for some sizes
    expect(captureClipping((8.9999 / masked) * 100, 0, masked, 2)).toHaveLength(1);
  });

  it("reports both ends, and a large share as such", () => {
    expect(captureClipping(pct(20), 5, pixels, 2)).toMatchObject([
      { end: "high", small: true },
      { end: "low", small: false },
    ]);
  });
});
