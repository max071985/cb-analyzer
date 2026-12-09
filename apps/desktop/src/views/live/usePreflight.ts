import { useEffect, useState, type RefObject } from "react";

/** What one sampled video frame looks like, measured where `build_calibrated_uvc_fff` looks. */
export interface FrameStats {
  /** Share of interior pixels whose channels differ by more than 22 (the backend's colour rule). */
  colourFrac: number;
  /** Interior luma spread; near 0 means a blank, frozen-menu or covered-lens picture. */
  lumaStd: number;
  /** Share of interior pixels at the very bottom / top of the 8-bit range (scale clipping). */
  lowFrac: number;
  highFrac: number;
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

export function measureFrame(data: Uint8ClampedArray, w: number, h: number): FrameStats {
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
      const l = 0.299 * r + 0.587 * g + 0.114 * b;
      if (l <= 2) low++;
      else if (l >= 253) high++;
      sum += l;
      sumSq += l * l;
      n++;
    }
  }
  if (n === 0) return { colourFrac: 0, lumaStd: 0, lowFrac: 0, highFrac: 0 };
  const mean = sum / n;
  return {
    colourFrac: coloured / n,
    lumaStd: Math.sqrt(Math.max(0, sumSq / n - mean * mean)),
    lowFrac: low / n,
    highFrac: high / n,
  };
}

/** Samples the live video about twice a second while `live`, so the dialog can say what is off. */
export function usePreflight(videoRef: RefObject<HTMLVideoElement | null>, live: boolean): FrameStats | null {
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
      setStats(measureFrame(ctx.getImageData(0, 0, W, H).data, W, H));
    };
    tick();
    const id = setInterval(tick, 600);
    return () => clearInterval(id);
  }, [videoRef, live]);

  return stats;
}
