/** The video camera chosen earlier, shared by Aim and the camera dialogs. */
const PREF_CAMERA = "cb-live-camera";
const PREF_LABEL = "cb-live-camera-label";

export type ErrKind = "none" | "denied" | "busy" | "lost" | "missing" | "other";

function readPref(key: string): string {
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

function writePref(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // storage unavailable
  }
}

export const readCameraChoice = () => ({ id: readPref(PREF_CAMERA), label: readPref(PREF_LABEL) });

export function writeCameraChoice(id: string, label: string) {
  writePref(PREF_CAMERA, id);
  writePref(PREF_LABEL, label);
}

/**
 * Why the stream could not start. A chosen camera that is not there is "missing": the default
 * camera is usually a webcam, which must not silently stand in for the thermal camera.
 */
export function classifyStreamError(e: unknown, chosenId: string): ErrKind {
  const name = e && typeof e === "object" && "name" in e ? String((e as { name: unknown }).name) : "";
  if (name === "NotFoundError" || name === "OverconstrainedError" || name === "DevicesNotFoundError") {
    return chosenId ? "missing" : "none";
  }
  if (name === "NotAllowedError" || name === "SecurityError" || name === "PermissionDeniedError") return "denied";
  if (name === "NotReadableError" || name === "AbortError" || name === "TrackStartError") return "busy";
  return "other";
}
