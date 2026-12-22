import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import styles from "../App.module.css";
import { api } from "../api";
import type { BoardSide, CameraCaptureEvent, CameraWatchErrorEvent } from "../types";
import { Icon, useToast } from "../ui";
import { useStrings } from "../useStrings";
import { watchStrings } from "../views/live/watchStrings";
import { CameraWatchStore } from "../views/live/watchStore";
import { useStore } from "./SessionProvider";

/** Where a capture belongs. Fixed when it arrives, so switching views cannot redirect it. */
export interface CaptureTarget {
  boardId: string;
  side: BoardSide;
}

export const cameraWatch = new CameraWatchStore({
  start: (deviceId) => api.startCameraWatch(deviceId),
  stop: () => api.stopCameraWatch(),
  listCameras: () => api.listFlirCameras(),
  listen: (onCapture, onError) =>
    Promise.all([
      listen<CameraCaptureEvent>("flir-camera-capture", (e) => onCapture(e.payload)),
      listen<CameraWatchErrorEvent>("flir-camera-watch-error", (e) => onError(e.payload)),
    ]),
});

export function useCameraWatch() {
  return useSyncExternalStore(cameraWatch.subscribe, cameraWatch.getState);
}

/** Shown in the top bar while captures are imported on every shutter press. */
export function CameraWatchChip() {
  const s = useStrings(watchStrings);
  const toast = useToast();
  const store = useStore();
  const { status } = useCameraWatch();

  // The chip is always mounted, so it is where the watch gets its texts and its fallback.
  const retry = { label: s.retry, onClick: () => cameraWatch.setEnabled(true) };
  cameraWatch.notices = {
    imported: (name) => toast.show({ tone: "ok", message: s.imported(name) }),
    startFailed: (why) => toast.show({ tone: "error", message: s.startFailed(why), action: retry }),
    importFailed: (name, why) => toast.show({ tone: "error", message: name ? s.importFailed(name, why) : s.problem(why) }),
    ended: (why) => toast.show({ tone: "error", message: s.ended(why), action: retry }),
    unclaimed: (path) => store.onFileDetected(path),
  };

  if (status !== "watching") return null;
  return (
    <button
      type="button"
      className={styles.chip}
      title={s.chipTitle}
      onClick={() => cameraWatch.setEnabled(false)}
      data-testid="chip-camera-watch"
    >
      <span className={styles.chipText}>{s.chip}</span>
      <Icon name="close" size={14} />
    </button>
  );
}
