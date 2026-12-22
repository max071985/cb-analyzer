import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { api } from "../../api";
import { readReferenceScale, sameScale } from "../../captureMethods";
import { formatGuidance, useI18n, type Locale } from "../../i18n";
import { captureVideoFrameCanvas, safeFileStem, saveCanvasSnapshot } from "../../snapshot";
import type { AlignmentMode, BoardSide, LiveAlignmentScore, ProfileRecord } from "../../types";
import { Button, Field, Icon, NumberInput, Segmented, Select, Slider, Spinner, Switch, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { roiOf } from "../boards/draft";
import styles from "./LiveView.module.css";
import { classifyStreamError, readCameraChoice, writeCameraChoice, type ErrKind } from "./cameraChoice";
import { formatTaken } from "./cameraFiles";
import { strings } from "./strings";
import type { CaptureTarget } from "../../state/cameraWatch";
import { useFlirStorage } from "./useFlirStorage";
import { clipFinding, COLOUR_LIMIT, usePreflight } from "./usePreflight";
import { useUvcCalibration } from "./useUvcCalibration";

export interface LiveViewProps {
  record: ProfileRecord;
  side: BoardSide;
  mode: AlignmentMode;
  onModeChange(m: AlignmentMode): void;
  onImportCapture(localPath: string, target?: CaptureTarget): void;
  onExit(): void;
}

type Strings = (typeof strings)["en"];
type Cam = { state: "off" } | { state: "starting" } | { state: "live" } | { state: "error"; kind: ErrKind };

const FRAME_W = 640;
const FRAME_H = 480;
const LOOP_MS = 450;
const ERROR_STREAK = 5;
const MINUS = "−";

const PREF_OUTLINE = "cb-live-outline";
const PREF_SOUND = "cb-live-sound";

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

const fmt = (n: number, digits: number) => n.toFixed(digits).replace("-", MINUS);

/** The short, readable-from-a-metre version of one backend guidance line. */
function headline(line: string, s: Strings, locale: Locale): string {
  if (/^Move closer/.test(line)) return s.closer;
  if (/^Move farther/.test(line)) return s.farther;
  if (line.startsWith("Shift camera left")) return s.left;
  if (line.startsWith("Shift camera right")) return s.right;
  if (line.startsWith("Shift camera up")) return s.up;
  if (line.startsWith("Shift camera down")) return s.down;
  const rot = line.match(/^Rotate board by (-?[\d.]+)/);
  if (rot) {
    const deg = fmt(Number(rot[1]), 1);
    return s.rotate(locale === "ru" ? deg.replace(".", ",") : deg);
  }
  if (/^Align board inside frame|^Low feature lock/.test(line)) return s.fit;
  if (/^Hold steady|^High reprojection/.test(line)) return s.steady;
  return formatGuidance([line], locale)[0];
}

export function LiveView(props: LiveViewProps) {
  const { record, side } = props;
  const s = useStrings(strings);
  const hasReference = !!(side === "front" ? record.golden_front_file : record.golden_back_file);
  if (!hasReference) {
    return (
      <div className={styles.empty}>
        <h2 className={styles.emptyTitle}>{s.noRefTitle(side === "front" ? s.front : s.back)}</h2>
        <p className={styles.emptyHelp}>{s.noRefHelp}</p>
        <Button variant="primary" onClick={props.onExit}>{s.exit}</Button>
      </div>
    );
  }
  return <Aim {...props} />;
}

function Aim({ record, side, mode, onModeChange, onImportCapture, onExit }: LiveViewProps) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const toast = useToast();
  const flir = useFlirStorage({
    autoImportDefault: true,
    getTarget: () => ({ boardId: record.profile.id, side }),
    onImported: (path, target) => onImportCapture(path, target ?? undefined),
  });
  const uvcCal = useUvcCalibration();
  const profileId = record.profile.id;
  const refFile = (side === "front" ? record.golden_front_file : record.golden_back_file) ?? "";
  const refKey = `${profileId}|${side}|${refFile}`;

  const [cam, setCam] = useState<Cam>({ state: "starting" });
  const [wantOn, setWantOn] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [session, setSession] = useState(0);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState(() => readCameraChoice().id);
  const [activeId, setActiveId] = useState("");
  const [outline, setOutline] = useState(() => {
    const n = Number(readPref(PREF_OUTLINE));
    return readPref(PREF_OUTLINE) !== null && n >= 0 && n <= 1 ? n : 0.65;
  });
  const [sound, setSound] = useState(() => readPref(PREF_SOUND) === "1");
  const [scored, setScored] = useState<{ key: string; res: LiveAlignmentScore } | null>(null);
  const [scoreError, setScoreError] = useState("");
  const [ghost, setGhost] = useState<{ key: string; url: string } | null>(null);
  const [videoRatio, setVideoRatio] = useState(FRAME_W / FRAME_H);
  const [savingSnap, setSavingSnap] = useState(false);

  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const audioRef = useRef<AudioContext | null>(null);
  const mounted = useRef(false);
  const soundRef = useRef(sound);
  const camRef = useRef(cam);
  const lockRef = useRef<{ key: string; locked: boolean }>({ key: "", locked: false });
  soundRef.current = sound;
  camRef.current = cam;

  const live = cam.state === "live";
  // Pre-flight for "Capture calibrated (.fff)": the same checks as the Calibrated video dialog.
  const preflight = usePreflight(videoRef, live, uvcCal.maskHud);
  const clip = preflight && clipFinding(preflight);
  const refScale = readReferenceScale(profileId, side, refFile);
  const scaleDiffers = !!refScale && !sameScale(refScale, { tMin: uvcCal.tMin, tMax: uvcCal.tMax });
  const calColour = !!preflight && preflight.colourFrac > COLOUR_LIMIT;
  const calProblem = !uvcCal.validRange
    ? s.uvcRangeInvalid
    : calColour
      ? s.chkColour(Math.round(preflight!.colourFrac * 100))
      : !clip
        ? null
        : clip.end === "high"
          ? clip.spot
            ? s.chkSpotHigh
            : s.chkClipHigh(clip.pct)
          : clip.spot
            ? s.chkSpotLow
            : s.chkClipLow(clip.pct);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const closeAudio = useCallback(() => {
    const ctx = audioRef.current;
    audioRef.current = null;
    if (ctx && ctx.state !== "closed") ctx.close().catch(() => {});
  }, []);
  useEffect(() => closeAudio, [closeAudio]);

  // The reference outline
  useEffect(() => {
    let on = true;
    api
      .getGoldenPreview(profileId, side)
      .then((p) => on && setGhost({ key: refKey, url: p.wireframe_url }))
      .catch(() => {});
    return () => {
      on = false;
    };
  }, [profileId, side, refKey]);
  const ghostUrl = ghost?.key === refKey ? ghost.url : null;

  // Camera list: refreshed when cameras come and go, and after permission (labels are empty before)
  const refreshDevices = useCallback(async () => {
    try {
      const all = await navigator.mediaDevices.enumerateDevices();
      if (mounted.current) setDevices(all.filter((d) => d.kind === "videoinput"));
    } catch {
      // no media devices in this environment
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

  // A camera shows up while the page explains that there is none: try again, once per change.
  useEffect(() => {
    const c = camRef.current;
    if (devices.length > 0 && c.state === "error" && c.kind === "none") start();
  }, [devices.length, start]);

  // A chosen camera that was missing is plugged in again.
  const chosenPresent = !!deviceId && devices.some((d) => d.deviceId === deviceId);
  useEffect(() => {
    const c = camRef.current;
    if (chosenPresent && c.state === "error" && c.kind === "missing") start();
  }, [chosenPresent, start]);

  // The stream. Every path that ends it stops every track, even when getUserMedia answers late.
  useEffect(() => {
    if (!wantOn) {
      setCam({ state: "off" });
      return;
    }
    const video = videoRef.current;
    let cancelled = false;
    let stream: MediaStream | null = null;
    setCam({ state: "starting" });
    setScored(null);

    (async () => {
      try {
        if (!navigator.mediaDevices?.getUserMedia) throw new DOMException("no media devices", "NotFoundError");
        const size = { width: { ideal: FRAME_W }, height: { ideal: FRAME_H } };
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
        setSession((n) => n + 1);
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
      closeAudio();
    };
  }, [wantOn, deviceId, attempt, refreshDevices, closeAudio]);

  const tone = useCallback((freq: number, ms: number, vol: number) => {
    if (!soundRef.current) return;
    try {
      const ctx = audioRef.current ?? new AudioContext();
      audioRef.current = ctx;
      if (ctx.state === "suspended") void ctx.resume();
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      const t = ctx.currentTime;
      osc.frequency.value = freq;
      gain.gain.setValueAtTime(0.0001, t);
      gain.gain.exponentialRampToValueAtTime(vol, t + 0.012);
      gain.gain.exponentialRampToValueAtTime(0.0001, t + ms / 1000);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(t);
      osc.stop(t + ms / 1000 + 0.02);
    } catch {
      // audio can be unavailable; the screen still says everything
    }
  }, []);

  // The scoring loop: one at a time, the next one scheduled only after the answer arrived.
  // A new loop replaces the old one when anything it depends on changes; the old one's late
  // answer is dropped because its `active` flag is off.
  useEffect(() => {
    if (!live) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let failures = 0;
    const key = `${profileId}|${side}|${mode}|${session}`;
    setScoreError("");

    const tick = async () => {
      const video = videoRef.current;
      const canvas = canvasRef.current;
      const g = canvas?.getContext("2d");
      if (active && video && canvas && g && video.readyState >= 2 && video.videoWidth > 0 && video.videoHeight > 0) {
        const vw = video.videoWidth;
        const vh = video.videoHeight;
        const scale = Math.min(1, FRAME_W / Math.max(vw, vh));
        const cw = Math.max(1, Math.round(vw * scale));
        const ch = Math.max(1, Math.round(vh * scale));
        if (canvas.width !== cw || canvas.height !== ch) {
          canvas.width = cw;
          canvas.height = ch;
        }
        g.drawImage(video, 0, 0, cw, ch);
        const frame = canvas.toDataURL("image/jpeg", 0.78);
        try {
          const res = await api.scoreLiveFrameB64(profileId, side, mode, frame);
          if (!active) return;
          failures = 0;
          setScoreError("");
          setScored({ key, res });
          const was = lockRef.current.key === key && lockRef.current.locked;
          lockRef.current = { key, locked: res.quality.passed };
          if (res.quality.passed) {
            if (!was) tone(880, 140, 0.09);
          } else if (res.quality.confidence_score > 45) {
            tone(440, 40, 0.025);
          }
        } catch (e) {
          if (!active) return;
          failures += 1;
          if (failures >= ERROR_STREAK) {
            // Never leave an old "locked" on screen that can no longer be confirmed.
            setScored(null);
            lockRef.current = { key, locked: false };
            setScoreError(typeof e === "string" ? e : e instanceof Error ? e.message : "");
          }
        }
      }
      if (active) timer = setTimeout(tick, LOOP_MS);
    };
    timer = setTimeout(tick, 250);
    return () => {
      active = false;
      if (timer) clearTimeout(timer);
    };
  }, [live, profileId, side, mode, session, tone]);

  const score = scored && scored.key === `${profileId}|${side}|${mode}|${session}` ? scored.res : null;
  const q = score?.quality ?? null;
  const locked = !!q?.passed && live;
  const quad = live ? score?.board_quad_norm ?? null : null;
  const roi = roiOf(record.profile, side);

  // What the one big instruction says
  let title: string;
  let help: string[] = [];
  const missing = cam.state === "error" && cam.kind === "missing";
  const missingName = readCameraChoice().label || s.missingUnnamed;
  if (missing) {
    title = s.missingTitle;
    help = [s.missingHelp(missingName)];
  } else if (cam.state === "error") {
    const k = cam.kind;
    title = k === "none" ? s.noCameraTitle : k === "denied" ? s.deniedTitle : k === "busy" ? s.busyTitle : k === "lost" ? s.lostTitle : s.otherTitle;
    help = [k === "none" ? s.noCameraHelp : k === "denied" ? s.deniedHelp : k === "busy" ? s.busyHelp : k === "lost" ? s.lostHelp : s.otherHelp];
  } else if (cam.state === "off") {
    title = s.off;
    help = [s.offHelp];
  } else if (cam.state === "starting") {
    title = s.starting;
  } else if (!q) {
    title = s.looking;
  } else if (q.passed) {
    title = s.locked;
  } else {
    const lines = q.guidance.filter((l) => l !== "Alignment locked");
    title = lines.length ? headline(lines[0], s, locale) : s.steady;
    help = formatGuidance(lines.slice(1), locale);
  }
  const problem = cam.state === "error";

  const pickCamera = (id: string) => {
    setDeviceId(id);
    writeCameraChoice(id, devices.find((d) => d.deviceId === id)?.label ?? "");
    setWantOn(true);
    setAttempt((a) => a + 1);
  };

  const camValue = deviceId || activeId;
  const percent = q ? Math.max(0, Math.min(100, Math.round(q.confidence_score))) : 0;

  const saveCameraSnapshot = async () => {
    const video = videoRef.current;
    if (!video || !live || savingSnap) return;
    const canvas = captureVideoFrameCanvas(video);
    if (!canvas) return;
    setSavingSnap(true);
    try {
      const stem = safeFileStem(`${record.profile.name || "camera"}-${side}`, "camera");
      const out = await saveCanvasSnapshot(canvas, stem, s.snapshotTitle);
      if (out) toast.show({ tone: "ok", message: s.snapshotSaved(out) });
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: s.snapshotFailed(why) });
    } finally {
      setSavingSnap(false);
    }
  };

  return (
    <div className={styles.root}>
      <div className={styles.stage}>
        <div className={styles.frame} style={{ "--ar": videoRatio } as CSSProperties} role="img" aria-label={s.view}>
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
          {ghostUrl && <img src={ghostUrl} alt="" className={styles.ghost} style={{ opacity: outline }} draggable={false} />}
          <svg className={styles.overlay} viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
            <rect x={roi.x * 100} y={roi.y * 100} width={roi.w * 100} height={roi.h * 100} className={styles.roiShade} />
            <rect x={roi.x * 100} y={roi.y * 100} width={roi.w * 100} height={roi.h * 100} className={styles.roi} />
            {quad && (
              <polygon
                points={quad.map((p) => `${p[0] * 100},${p[1] * 100}`).join(" ")}
                className={styles.quad}
                style={{ stroke: locked ? "var(--ok)" : "var(--warn)", fill: locked ? "var(--ok)" : "var(--warn)" }}
              />
            )}
          </svg>
        </div>
        <canvas ref={canvasRef} width={FRAME_W} height={FRAME_H} hidden />
      </div>

      <aside className={styles.panel}>
        <div className={styles.top}>
          <h2 className={cx(styles.headline, locked && styles.locked)} aria-live="polite">
            {cam.state === "starting" && <Spinner size={22} className={styles.spin} />}
            {title}
          </h2>
          {help.map((h) => (
            <p key={h} className={styles.help}>{h}</p>
          ))}
          {missing && <Button onClick={() => pickCamera("")}>{s.useDefaultCamera}</Button>}

          {live && (
            <div className={styles.meter}>
              <div className={styles.meterRow}>
                <span>{s.confidence}</span>
                <span className={styles.num}>{q ? `${percent}%` : ""}</span>
              </div>
              <div
                className={styles.bar}
                role="progressbar"
                aria-label={s.confidence}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={percent}
              >
                <span className={cx(styles.fill, locked && styles.fillOk)} style={{ width: `${percent}%` }} />
              </div>
              {scoreError !== "" && <p className={styles.warn}>{s.scoreError(scoreError)}</p>}
            </div>
          )}

          {q && live && (
            <details className={styles.details}>
              <summary><Icon name="chevron-down" size={14} className={styles.caret} />{s.details}</summary>
              <dl>
                <dt>{s.inliers}</dt>
                <dd>{q.inliers}</dd>
                <dt>{s.error}</dt>
                <dd>{fmt(q.mean_reproj_err_px, 2)} px</dd>
                <dt>{s.scale}</dt>
                <dd>{fmt(q.scale_factor, 3)}&times;</dd>
                <dt>{s.tilt}</dt>
                <dd>{fmt(q.rotation_deg, 1)}&deg;</dd>
                <dt>{s.shift}</dt>
                <dd>{fmt(q.center_shift_px, 1)} px</dd>
              </dl>
            </details>
          )}
        </div>

        <div className={styles.controls}>
          <Field label={s.camera}>
            <Select value={camValue} onChange={(e) => pickCamera(e.target.value)} disabled={devices.length === 0}>
              {devices.length === 0 && <option value="">{s.noCameraOption}</option>}
              {missing && !devices.some((d) => d.deviceId === deviceId) && (
                <option value={deviceId}>{s.missingOption(missingName)}</option>
              )}
              {devices.map((d, i) => (
                <option key={d.deviceId || i} value={d.deviceId}>
                  {d.label || s.cameraN(i + 1)}
                </option>
              ))}
            </Select>
          </Field>
          <Segmented<AlignmentMode>
            label={s.holding}
            options={[
              { value: "handheld", label: s.handheld },
              { value: "fixed", label: s.stand },
            ]}
            value={mode}
            onChange={onModeChange}
          />
          <Field label={s.outline}>
            <Slider
              min={0}
              max={1}
              step={0.05}
              value={outline}
              onChange={(n) => {
                setOutline(n);
                writePref(PREF_OUTLINE, String(n));
              }}
            />
          </Field>
          <Switch
            checked={sound}
            label={s.sound}
            onChange={(on) => {
              setSound(on);
              writePref(PREF_SOUND, on ? "1" : "0");
              if (!on) closeAudio();
            }}
          />
          <div className={styles.flirBox}>
            <div className={styles.flirRow}>
              <span className={cx(styles.flirStatus, flir.activeCamera && styles.flirOk)}>
                {flir.checking
                  ? s.flirChecking
                  : flir.activeCamera
                    ? s.flirConnected(flir.activeCamera.friendly_name || flir.activeCamera.description || "FLIR")
                    : `${s.flirDisconnected} ${s.usbStepAwake}`}
              </span>
              {!flir.activeCamera && (
                <Button onClick={() => void flir.refreshCamera()}>{s.refreshCamera}</Button>
              )}
            </div>
            {flir.activeCamera && (
              <Switch
                checked={flir.autoImport}
                disabled={!flir.activeCamera.is_flir}
                label={s.autoImport}
                onChange={flir.setAutoImport}
              />
            )}
            {flir.activeCamera && !flir.activeCamera.is_flir && (
              <p className={styles.flirStatus} role="alert">
                {s.usbNotFlir(flir.activeCamera.friendly_name || flir.activeCamera.description || "USB")}
              </p>
            )}
            {flir.listError && (
              <p className={styles.flirStatus} role="alert">
                {s.listFailed(flir.listError)} <Button size="sm" onClick={() => void flir.retryListing()}>{s.retry}</Button>
              </p>
            )}
            {flir.watchError && (
              <p className={styles.flirStatus} role="alert">
                {s.watchFailed(flir.watchError)}{" "}
                <Button size="sm" onClick={() => flir.setAutoImport(true)}>{s.retry}</Button>
              </p>
            )}
            {flir.activeCamera?.is_flir && flir.selectedCapture && (
              <p className={styles.flirStatus}>{s.latestFile(formatTaken(flir.selectedCapture, locale))}</p>
            )}
            {flir.activeCamera && flir.truncated && <p className={styles.flirStatus}>{s.listTruncated}</p>}
          </div>
          <div className={styles.flirBox}>
            <div className={styles.flirRow}>
              <span className={styles.uvcTitle}>{s.uvcCalSection}</span>
              <span className={styles.flirStatus}>{s.uvcCalSetup}</span>
            </div>
            <div className={styles.uvcGrid}>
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
            </div>
            <Switch
              checked={uvcCal.maskHud}
              label={s.uvcMaskHud}
              onChange={uvcCal.setMaskHud}
            />
            {live && calProblem && (
              <p className={styles.flirStatus} role="status" data-testid="aim-cal-check">
                {calProblem}
              </p>
            )}
            {scaleDiffers && (
              <p className={styles.warn} role="status" data-testid="aim-cal-scale">
                {s.chkRefScaleDiffers(refScale.tMin, refScale.tMax)}{" "}
                <Button
                  size="sm"
                  onClick={() => {
                    uvcCal.setTMin(refScale.tMin);
                    uvcCal.setTMax(refScale.tMax);
                  }}
                >
                  {s.useRefScale}
                </Button>
              </p>
            )}
          </div>
        </div>

        <div className={styles.actions}>
          <Button
            variant="primary"
            icon="camera"
            disabled={!live || uvcCal.capturing || !uvcCal.validRange || calColour}
            onClick={() =>
              void uvcCal.captureAndImport(
                videoRef.current,
                `${record.profile.name || "board"}-${side}-uvc`,
                // The scale is not passed on: a side open in Aim already has its reference.
                (path) => onImportCapture(path, { boardId: profileId, side }),
              )
            }
          >
            {uvcCal.capturing ? s.capturingUvcFff : s.captureUvcFff}
          </Button>
          {flir.activeCamera && (
            <Button
              disabled={flir.importing || !flir.activeCamera.is_flir}
              onClick={() => void flir.importSelected()}
            >
              {flir.importing ? s.importingCapture : s.importLatest}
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
          <Button
            variant="ghost"
            disabled={!live || savingSnap}
            onClick={() => void saveCameraSnapshot()}
          >
            {savingSnap ? s.savingSnapshot : s.savePreviewPng}
          </Button>
          {cam.state === "off" || problem ? (
            <Button onClick={start}>{s.start}</Button>
          ) : (
            <Button onClick={() => setWantOn(false)}>{s.stop}</Button>
          )}
          <Button variant="ghost" onClick={onExit}>{s.exit}</Button>
          <p className={styles.uvcNote}>
            {flir.activeCamera && flir.autoImport ? s.autoImportHint : s.uvcNote}
          </p>
        </div>
      </aside>
    </div>
  );
}
