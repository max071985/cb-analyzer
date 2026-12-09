import type { BoardSide } from "./types";

/** `CameraInfo` model written into calibrated video captures (`cb_core::uvc::UVC_CALIBRATED_CAMERA_MODEL`). */
export const CALIBRATED_VIDEO_MODEL = "FLIR C5 (UVC Calibrated)";

export const isCalibratedVideo = (cameraModel: string | null | undefined) => cameraModel === CALIBRATED_VIDEO_MODEL;

/** The locked on-camera scale a calibrated video capture was mapped onto. */
export interface UvcScale {
  tMin: number;
  tMax: number;
}

const key = (profileId: string, side: BoardSide) => `cb-uvc-ref-scale|${profileId}|${side}`;

/**
 * Remembers the scale used for a calibrated video reference. Bound to the reference file, so
 * replacing the reference by any other means makes the stored scale stop applying.
 */
export function rememberReferenceScale(profileId: string, side: BoardSide, refFile: string | null | undefined, scale: UvcScale) {
  if (!refFile) return;
  try {
    localStorage.setItem(key(profileId, side), JSON.stringify({ refFile, tMin: scale.tMin, tMax: scale.tMax }));
  } catch {
    // storage unavailable
  }
}

/** The scale the current reference was captured with, when it was a calibrated video capture made here. */
export function readReferenceScale(profileId: string, side: BoardSide, refFile: string | null | undefined): UvcScale | null {
  if (!refFile) return null;
  try {
    const raw = localStorage.getItem(key(profileId, side));
    if (!raw) return null;
    const v = JSON.parse(raw) as { refFile?: unknown; tMin?: unknown; tMax?: unknown };
    if (v.refFile !== refFile || typeof v.tMin !== "number" || typeof v.tMax !== "number") return null;
    return { tMin: v.tMin, tMax: v.tMax };
  } catch {
    return null;
  }
}

export const sameScale = (a: UvcScale, b: UvcScale) => Math.abs(a.tMin - b.tMin) < 0.05 && Math.abs(a.tMax - b.tMax) < 0.05;
