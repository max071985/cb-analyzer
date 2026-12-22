import { useEffect, useState, type RefObject } from "react";
import { CLIP_SPOT_PX, isHudPixel, largestArea } from "./clipping";

/** What one sampled video frame looks like, measured where `build_calibrated_uvc_fff` looks. */
export interface FrameStats {
  /** Share of interior pixels whose channels differ by more than 22 (the backend's colour rule). */
  colourFrac: number;
  /** Interior luma spread; near 0 means a blank, frozen-menu or covered-lens picture. */
  lumaStd: number;
  /** Share of interior pixels at the very bottom / top of the 8-bit range (scale clipping). */
  lowFrac: number;
  highFrac: number;
  /** Largest connected area at the bottom / top of the range anywhere outside the HUD, in pixels. */
  lowSpot: number;
  highSpot: number;
}

/** The backend refuses a capture above this colour share (`uvc.rs`). */
export const COLOUR_LIMIT = 0.12;
/** Warn when more than this share of the picture sits at either end of the scale. */
export const CLIP_LIMIT = 0.03;
/** Below this luma spread the picture shows no usable detail. */
export const FLAT_LIMIT = 2.5;

const W = 160;
const H = 120;

/** Interior region the backend checks, in fractions of width / height (excludes the C5 HUD). */
const X0 = 0.18;
const X1 = 0.78;
const Y0 = 0.15;
const Y1 = 0.82;

const lumaAt = (data: Uint8ClampedArray, i: number) => 0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2];

/** Small clipped parts can sit anywhere on the board, so this looks at all of the frame. */
function clippedSpots(data: Uint8ClampedArray, w: number, h: number, maskHud: boolean) {
  const low = new Uint8Array(w * h);
  const high = new Uint8Array(w * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      if (maskHud && isHudPixel((x + 0.5) / w, (y + 0.5) / h)) continue;
      const l = lumaAt(data, (y * w + x) * 4);
      if (l <= 2) low[y * w + x] = 1;
      else if (l >= 253) high[y * w + x] = 1;
    }
  }
  return { lowSpot: largestArea(low, w), highSpot: largestArea(high, w) };
}

export function measureFrame(data: Uint8ClampedArray, w: number, h: number, maskHud = true): FrameStats {
  const x0 = Math.floor(w * X0);
  const x1 = Math.floor(w * X1);
  const y0 = Math.floor(h * Y0);
  const y1 = Math.floor(h * Y1);
  let n = 0;
  let coloured = 0;
  let low = 0;
  let high = 0;
  let sum = 0;
  let sumSq = 0;
  for (let y = y0; y < y1; y++) {
    for (let x = x0; x < x1; x++) {
      const i = (y * w + x) * 4;
      const r = data[i];
      const g = data[i + 1];
      const b = data[i + 2];
      const spread = Math.max(r, g, b) - Math.min(r, g, b);
      if (spread > 22) coloured++;
      const l = lumaAt(data, i);
      if (l <= 2) low++;
      else if (l >= 253) high++;
      sum += l;
      sumSq += l * l;
      n++;
    }
  }
  if (n === 0) return { colourFrac: 0, lumaStd: 0, lowFrac: 0, highFrac: 0, lowSpot: 0, highSpot: 0 };
  const mean = sum / n;
  return {
    colourFrac: coloured / n,
    lumaStd: Math.sqrt(Math.max(0, sumSq / n - mean * mean)),
    lowFrac: low / n,
    highFrac: high / n,
    ...clippedSpots(data, w, h, maskHud),
  };
}

export interface ClipFinding {
  end: "high" | "low";
  /** A small area only; otherwise a share of the picture worth naming. */
  spot: boolean;
  pct: number;
}

/** The clipping to tell the user about before capturing, hot end first. */
export function clipFinding(f: FrameStats): ClipFinding | null {
  if (f.highFrac > CLIP_LIMIT) return { end: "high", spot: false, pct: Math.round(f.highFrac * 100) };
  if (f.highSpot >= CLIP_SPOT_PX) return { end: "high", spot: true, pct: 0 };
  if (f.lowFrac > CLIP_LIMIT) return { end: "low", spot: false, pct: Math.round(f.lowFrac * 100) };
  if (f.lowSpot >= CLIP_SPOT_PX) return { end: "low", spot: true, pct: 0 };
  return null;
}

/** Samples the live video about twice a second while `live`, so the dialog can say what is off. */
export function usePreflight(
  videoRef: RefObject<HTMLVideoElement | null>,
  live: boolean,
  maskHud = true,
): FrameStats | null {
  const [stats, setStats] = useState<FrameStats | null>(null);

  useEffect(() => {
    if (!live) {
      setStats(null);
      return;
    }
    const canvas = document.createElement("canvas");
    canvas.width = W;
    canvas.height = H;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return;
    const tick = () => {
      const v = videoRef.current;
      if (!v || v.readyState < 2 || v.videoWidth === 0) return;
      ctx.drawImage(v, 0, 0, W, H);
      setStats(measureFrame(ctx.getImageData(0, 0, W, H).data, W, H, maskHud));
    };
    tick();
    const id = setInterval(tick, 600);
    return () => clearInterval(id);
  }, [videoRef, live, maskHud]);

  return stats;
}
