import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Field, Select, Spinner } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import styles from "./CameraSnapshotDialog.module.css";
import { strings } from "./strings";

type ErrKind = "none" | "denied" | "busy" | "lost" | "other";
export type Cam = { state: "off" } | { state: "starting" } | { state: "live" } | { state: "error"; kind: ErrKind };

const PREF_CAMERA = "cb-live-camera";

function readPref(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writePref(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // storage unavailable
  }
}

function classify(e: unknown): ErrKind {
  const name = e && typeof e === "object" && "name" in e ? String((e as { name: unknown }).name) : "";
  if (name === "NotFoundError" || name === "OverconstrainedError" || name === "DevicesNotFoundError") return "none";
  if (name === "NotAllowedError" || name === "SecurityError" || name === "PermissionDeniedError") return "denied";
  if (name === "NotReadableError" || name === "AbortError" || name === "TrackStartError") return "busy";
  return "other";
}

/** One USB/UVC video stream with device choice, shared by the camera dialogs. */
export function useCameraStream() {
  const [cam, setCam] = useState<Cam>({ state: "starting" });
  const [wantOn, setWantOn] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState(() => readPref(PREF_CAMERA) ?? "");
  const [activeId, setActiveId] = useState("");
  const [videoRatio, setVideoRatio] = useState(4 / 3);

  const videoRef = useRef<HTMLVideoElement>(null);
  const mounted = useRef(false);
  const camRef = useRef(cam);
  camRef.current = cam;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const refreshDevices = useCallback(async () => {
    try {
      const all = await navigator.mediaDevices.enumerateDevices();
      if (mounted.current) setDevices(all.filter((d) => d.kind === "videoinput"));
    } catch {
      // no media devices
    }
  }, []);

  useEffect(() => {
    void refreshDevices();
    const md = navigator.mediaDevices;
    md?.addEventListener?.("devicechange", refreshDevices);
    return () => md?.removeEventListener?.("devicechange", refreshDevices);
  }, [refreshDevices]);

  const start = useCallback(() => {
    setWantOn(true);
    setAttempt((a) => a + 1);
  }, []);
  const stop = useCallback(() => setWantOn(false), []);

  useEffect(() => {
    const c = camRef.current;
    if (devices.length > 0 && c.state === "error" && c.kind === "none") start();
  }, [devices.length, start]);

  useEffect(() => {
    if (!wantOn) {
      setCam({ state: "off" });
      return;
    }
    const video = videoRef.current;
    let cancelled = false;
    let stream: MediaStream | null = null;
    setCam({ state: "starting" });

    (async () => {
      try {
        if (!navigator.mediaDevices?.getUserMedia) throw new DOMException("no media devices", "NotFoundError");
        const size = { width: { ideal: 640 }, height: { ideal: 480 } };
        const got = await navigator.mediaDevices.getUserMedia({
          video: deviceId ? { deviceId: { exact: deviceId }, ...size } : size,
        });
        if (cancelled) {
          got.getTracks().forEach((t) => t.stop());
          return;
        }
        stream = got;
        const track = got.getVideoTracks()[0];
        track?.addEventListener("ended", () => {
          if (!cancelled) setCam({ state: "error", kind: "lost" });
        });
        if (video) {
          video.srcObject = got;
          await video.play().catch((e: unknown) => {
            if (!cancelled) throw e;
          });
          if (!cancelled && video.videoWidth > 0 && video.videoHeight > 0) {
            setVideoRatio(video.videoWidth / video.videoHeight);
          }
        }
        if (cancelled) return;
        setActiveId(track?.getSettings().deviceId ?? "");
        setCam({ state: "live" });
        void refreshDevices();
      } catch (e) {
        if (cancelled) return;
        const kind = classify(e);
        const name = e && typeof e === "object" && "name" in e ? String((e as { name: unknown }).name) : "";
        if (deviceId && name === "OverconstrainedError") {
          setDeviceId("");
          return;
        }
        setCam({ state: "error", kind });
      }
    })();

    return () => {
      cancelled = true;
      stream?.getTracks().forEach((t) => t.stop());
      if (video) video.srcObject = null;
    };
  }, [wantOn, deviceId, attempt, refreshDevices]);

  const selectDevice = useCallback((id: string) => {
    setDeviceId(id);
    writePref(PREF_CAMERA, id);
    setWantOn(true);
  }, []);

  return {
    videoRef,
    cam,
    live: cam.state === "live",
    start,
    stop,
    devices,
    deviceId,
    activeId,
    selectDevice,
    videoRatio,
    setVideoRatio,
  };
}

export type CameraStream = ReturnType<typeof useCameraStream>;

/** Video frame with status overlay, plus the camera picker row. */
export function CameraStage({ stream, barExtra }: { stream: CameraStream; barExtra?: ReactNode }) {
  const s = useStrings(strings);
  const { cam, live } = stream;

  let statusTitle = "";
  let statusHelp = "";
  if (cam.state === "error") {
    const k = cam.kind;
    statusTitle =
      k === "none"
        ? s.noCameraTitle
        : k === "denied"
          ? s.deniedTitle
          : k === "busy"
            ? s.busyTitle
            : k === "lost"
              ? s.lostTitle
              : s.otherTitle;
    statusHelp =
      k === "none"
        ? s.noCameraHelp
        : k === "denied"
          ? s.deniedHelp
          : k === "busy"
            ? s.busyHelp
            : k === "lost"
              ? s.lostHelp
              : s.otherHelp;
  } else if (cam.state === "off") {
    statusTitle = s.off;
    statusHelp = s.offHelp;
  } else if (cam.state === "starting") {
    statusTitle = s.starting;
  }

  return (
    <>
      <div className={styles.stage}>
        <div className={styles.frame} style={{ "--ar": stream.videoRatio } as CSSProperties}>
          <video
            ref={stream.videoRef}
            className={cx(styles.video, !live && styles.hidden)}
            muted
            playsInline
            autoPlay
            onLoadedMetadata={(e) => {
              const { videoWidth: w, videoHeight: h } = e.currentTarget;
              if (w > 0 && h > 0) stream.setVideoRatio(w / h);
            }}
          />
          {!live && (
            <div className={styles.overlay}>
              {cam.state === "starting" && <Spinner size={24} />}
              <p className={styles.title}>{statusTitle}</p>
              {statusHelp && <p className={styles.help}>{statusHelp}</p>}
            </div>
          )}
        </div>
      </div>
      <div className={styles.barRow}>
        <div className={styles.bar}>
          <Field label={s.camera}>
            <Select
              value={stream.deviceId || stream.activeId}
              onChange={(e) => stream.selectDevice(e.target.value)}
              disabled={stream.devices.length === 0}
            >
              {stream.devices.length === 0 && <option value="">{s.noCameraOption}</option>}
              {stream.devices.map((d, i) => (
                <option key={d.deviceId || i} value={d.deviceId}>
                  {d.label || s.cameraN(i + 1)}
                </option>
              ))}
            </Select>
          </Field>
        </div>
        {barExtra}
      </div>
    </>
  );
}
