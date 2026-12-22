import type { BoardSide } from "../types";

/** Where a capture belongs. Fixed when it arrives, so switching views cannot redirect it. */
export interface CaptureTarget {
  boardId: string;
  side: BoardSide;
}

/** Shown in the top bar while captures are imported on every shutter press. */
export function CameraWatchChip() {
  return null;
}
