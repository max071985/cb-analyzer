import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Button, Field, Select, Spinner } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { classifyStreamError, readCameraChoice, writeCameraChoice, type ErrKind } from "./cameraChoice";
import styles from "./CameraSnapshotDialog.module.css";
import { strings } from "./strings";

export type Cam = { state: "off" } | { state: "starting" } | { state: "live" } | { state: "error"; kind: ErrKind };

/** One USB/UVC video stream with device choice, shared by the camera dialogs. */
export function useCameraStream() {
  const [cam, setCam] = useState<Cam>({ state: "starting" });
  const [wantOn, setWantOn] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState(() => readCameraChoice().id);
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
        // So a later "missing" message can name the camera.
        if (deviceId && track?.label) writeCameraChoice(deviceId, track.label);
        setCam({ state: "live" });
        void refreshDevices();
      } catch (e) {
        if (cancelled) return;
        setCam({ state: "error", kind: classifyStreamError(e, deviceId) });
      }
    })();

    return () => {
      cancelled = true;
      stream?.getTracks().forEach((t) => t.stop());
      if (video) video.srcObject = null;
    };
  }, [wantOn, deviceId, attempt, refreshDevices]);

  // A chosen camera that was missing is plugged in again.
  const chosenPresent = !!deviceId && devices.some((d) => d.deviceId === deviceId);
  useEffect(() => {
    const c = camRef.current;
    if (chosenPresent && c.state === "error" && c.kind === "missing") start();
  }, [chosenPresent, start]);

  const selectDevice = useCallback(
    (id: string) => {
      setDeviceId(id);
      writeCameraChoice(id, devices.find((d) => d.deviceId === id)?.label ?? "");
      setWantOn(true);
      setAttempt((a) => a + 1);
    },
    [devices],
  );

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
    chosenLabel: readCameraChoice().label,
    videoRatio,
    setVideoRatio,
  };
}

export type CameraStream = ReturnType<typeof useCameraStream>;

/** Video frame with status overlay, plus the camera picker row. */
export function CameraStage({ stream, barExtra }: { stream: CameraStream; barExtra?: ReactNode }) {
  const s = useStrings(strings);
  const { cam, live } = stream;
  const missing = cam.state === "error" && cam.kind === "missing";
  const missingName = stream.chosenLabel || s.missingUnnamed;

  let statusTitle = "";
  let statusHelp = "";
  if (cam.state === "error") {
    const k = cam.kind;
    statusTitle =
      k === "missing"
        ? s.missingTitle
        : k === "none"
        ? s.noCameraTitle
        : k === "denied"
          ? s.deniedTitle
          : k === "busy"
            ? s.busyTitle
            : k === "lost"
              ? s.lostTitle
              : s.otherTitle;
    statusHelp =
      k === "missing"
        ? s.missingHelp(missingName)
        : k === "none"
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
              {missing && <Button onClick={() => stream.selectDevice("")}>{s.useDefaultCamera}</Button>}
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
              {missing && !stream.devices.some((d) => d.deviceId === stream.deviceId) && (
                <option value={stream.deviceId}>{s.missingOption(missingName)}</option>
              )}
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
