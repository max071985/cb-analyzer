import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { captureVideoFrameCanvas, safeFileStem, saveCanvasSnapshot } from "../../snapshot";
import { Button, Dialog, Field, NumberInput, Select, Spinner, Switch, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import styles from "./CameraSnapshotDialog.module.css";
import { strings } from "./strings";
import { useFlirStorage } from "./useFlirStorage";
import { useUvcCalibration } from "./useUvcCalibration";

export interface CameraSnapshotDialogProps {
  defaultStem?: string;
  importActionLabel?: string;
  onImportCapture?: (localPath: string) => void | Promise<void>;
  onClose(): void;
}

type ErrKind = "none" | "denied" | "busy" | "lost" | "other";
type Cam = { state: "off" } | { state: "starting" } | { state: "live" } | { state: "error"; kind: ErrKind };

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

function formatSizeKb(bytes: number): string {
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function CameraSnapshotDialog({
  defaultStem = "camera",
  importActionLabel,
  onImportCapture,
  onClose,
}: CameraSnapshotDialogProps) {
  const s = useStrings(strings);
  const toast = useToast();
  const flir = useFlirStorage({
    autoImportDefault: !!onImportCapture,
    onImported: onImportCapture ? (path) => onImportCapture(path) : undefined,
  });
  const uvcCal = useUvcCalibration();
  const [cam, setCam] = useState<Cam>({ state: "starting" });
  const [wantOn, setWantOn] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState(() => readPref(PREF_CAMERA) ?? "");
  const [activeId, setActiveId] = useState("");
  const [videoRatio, setVideoRatio] = useState(4 / 3);
  const [saving, setSaving] = useState(false);

  const videoRef = useRef<HTMLVideoElement>(null);
  const mounted = useRef(false);
  const camRef = useRef(cam);
  camRef.current = cam;

  const live = cam.state === "live";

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

  const saveSnapshot = async () => {
    const video = videoRef.current;
    if (!video || !live || saving) return;
    const canvas = captureVideoFrameCanvas(video);
    if (!canvas) return;
    setSaving(true);
    try {
      const out = await saveCanvasSnapshot(canvas, safeFileStem(defaultStem, "camera"), s.snapshotTitle);
      if (out) toast.show({ tone: "ok", message: s.snapshotSaved(out) });
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: s.snapshotFailed(why) });
    } finally {
      setSaving(false);
    }
  };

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
    <Dialog
      title={s.cameraDialogTitle}
      size="md"
      onClose={onClose}
      footer={
        <>
          <span className={styles.note}>
            {flir.activeCamera && flir.autoImport ? s.autoImportHint : s.uvcNote}
          </span>
          <Button onClick={onClose}>{s.close}</Button>
          {cam.state === "off" || cam.state === "error" ? (
            <Button onClick={start}>{s.start}</Button>
          ) : (
            <Button onClick={() => setWantOn(false)}>{s.stop}</Button>
          )}
          <Button
            disabled={!live || saving}
            onClick={() => void saveSnapshot()}
          >
            {saving ? s.savingSnapshot : s.savePreviewPng}
          </Button>
          {flir.activeCamera && flir.selectedCapture && (
            <Button
              disabled={flir.importing}
              onClick={() => void flir.saveSelectedRaw()}
            >
              {s.saveRadiometricJpg}
            </Button>
          )}
          <Button
            disabled={!live || uvcCal.capturing}
            onClick={() => void uvcCal.captureAndSave(videoRef.current, `${defaultStem}-uvc`)}
          >
            {uvcCal.capturing ? s.capturingUvcFff : s.saveUvcFff}
          </Button>
          {onImportCapture && (
            <Button
              variant={flir.activeCamera ? "secondary" : "primary"}
              icon="camera"
              disabled={!live || uvcCal.capturing}
              onClick={() =>
                void uvcCal.captureAndImport(videoRef.current, `${defaultStem}-uvc`, onImportCapture)
              }
            >
              {uvcCal.capturing ? s.capturingUvcFff : s.captureUvcFff}
            </Button>
          )}
          {flir.activeCamera?.supports_remote_capture && (
            <Button
              disabled={flir.triggering}
              onClick={() => void flir.triggerShutter()}
            >
              {flir.triggering ? s.triggeringShutter : s.triggerShutter}
            </Button>
          )}
          {onImportCapture && flir.activeCamera && (
            <Button
              variant="primary"
              icon="camera"
              disabled={!flir.selectedCapture || flir.importing}
              onClick={() => void flir.importSelected()}
            >
              {flir.importing
                ? s.importingCapture
                : (importActionLabel ??
                    (flir.selectedObjectId === flir.captures[0]?.object_id ? s.importLatest : s.importSelected))}
            </Button>
          )}
        </>
      }
    >
      <div className={styles.root}>
        <div className={styles.stage}>
          <div className={styles.frame} style={{ "--ar": videoRatio } as CSSProperties}>
            <video
              ref={videoRef}
              className={cx(styles.video, !live && styles.hidden)}
              muted
              playsInline
              autoPlay
              onLoadedMetadata={(e) => {
                const { videoWidth: w, videoHeight: h } = e.currentTarget;
                if (w > 0 && h > 0) setVideoRatio(w / h);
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
                value={deviceId || activeId}
                onChange={(e) => {
                  const id = e.target.value;
                  setDeviceId(id);
                  writePref(PREF_CAMERA, id);
                  setWantOn(true);
                }}
                disabled={devices.length === 0}
              >
                {devices.length === 0 && <option value="">{s.noCameraOption}</option>}
                {devices.map((d, i) => (
                  <option key={d.deviceId || i} value={d.deviceId}>
                    {d.label || s.cameraN(i + 1)}
                  </option>
                ))}
              </Select>
            </Field>
          </div>
          <Button onClick={() => void flir.refreshCamera()}>{s.refreshCamera}</Button>
        </div>

        <div className={styles.flirBox}>
          <div className={styles.flirHead}>
            <span className={styles.flirTitle}>{s.flirSection}</span>
            <span className={cx(styles.flirStatus, flir.activeCamera && styles.flirOk)}>
              {flir.checking
                ? s.flirChecking
                : flir.activeCamera
                  ? s.flirConnected(flir.activeCamera.friendly_name || flir.activeCamera.description || "FLIR")
                  : s.flirDisconnected}
            </span>
          </div>
          {flir.activeCamera && (
            <div className={styles.flirControls}>
              <div className={styles.captureSelect}>
                <Field label={s.cameraCaptures}>
                  <Select
                    value={flir.selectedObjectId}
                    onChange={(e) => flir.setSelectedObjectId(e.target.value)}
                    disabled={flir.captures.length === 0}
                  >
                    {flir.captures.length === 0 && <option value="">{s.noCameraCaptures}</option>}
                    {flir.captures.map((c) => (
                      <option key={c.object_id} value={c.object_id}>
                        {`${c.file_name} (${formatSizeKb(c.size_bytes)})`}
                      </option>
                    ))}
                  </Select>
                </Field>
              </div>
              {onImportCapture && (
                <Switch
                  checked={flir.autoImport}
                  label={s.autoImport}
                  onChange={flir.setAutoImport}
                />
              )}
            </div>
          )}
        </div>

        <div className={styles.flirBox}>
          <div className={styles.flirHead}>
            <span className={styles.flirTitle}>{s.uvcCalSection}</span>
            <span className={styles.flirStatus}>{s.uvcCalSetup}</span>
          </div>
          <div className={styles.uvcCalGrid}>
            <Field label={s.uvcTMin}>
              <NumberInput
                value={uvcCal.tMin}
                onChange={uvcCal.setTMin}
                min={-40}
                max={499}
                step={1}
                suffix="°C"
              />
            </Field>
            <Field label={s.uvcTMax}>
              <NumberInput
                value={uvcCal.tMax}
                onChange={uvcCal.setTMax}
                min={-39}
                max={500}
                step={1}
                suffix="°C"
              />
            </Field>
            <Switch
              checked={uvcCal.maskHud}
              label={s.uvcMaskHud}
              onChange={uvcCal.setMaskHud}
            />
          </div>
        </div>
      </div>
    </Dialog>
  );
}
