import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { formatGuidance, useI18n } from "../i18n";
import type {
  AlignmentMode,
  BoardSide,
  GoldenPreviewPayload,
  LiveAlignmentScore,
  ProfileRecord,
} from "../types";

interface Props {
  record: ProfileRecord;
  side: BoardSide;
  mode: AlignmentMode;
  onModeChange: (m: AlignmentMode) => void;
}

export function LiveCoachView({ record, side, mode, onModeChange }: Props) {
  const { locale, t } = useI18n();
  const [golden, setGolden] = useState<GoldenPreviewPayload | null>(null);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState<string>("");
  const [streaming, setStreaming] = useState<boolean>(false);
  const [ghostOpacity, setGhostOpacity] = useState<number>(0.65);
  const [audioBeep, setAudioBeep] = useState<boolean>(false);
  const [score, setScore] = useState<LiveAlignmentScore | null>(null);
  const [err, setErr] = useState<string>("");

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const workCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);

  useEffect(() => {
    api
      .getGoldenPreview(record.profile.id, side)
      .then(setGolden)
      .catch(() => setGolden(null));
  }, [record.profile.id, side]);

  useEffect(() => {
    navigator.mediaDevices
      ?.enumerateDevices()
      .then((list) => {
        const cams = list.filter((d) => d.kind === "videoinput");
        setDevices(cams);
        if (cams.length > 0 && !deviceId) setDeviceId(cams[0].deviceId);
      })
      .catch(() => {});
  }, [deviceId]);

  const stopCamera = () => {
    const stream = videoRef.current?.srcObject as MediaStream | null;
    stream?.getTracks().forEach((tr) => tr.stop());
    if (videoRef.current) videoRef.current.srcObject = null;
    setStreaming(false);
  };

  const startCamera = async () => {
    setErr("");
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        video: deviceId ? { deviceId: { exact: deviceId }, width: 640, height: 480 } : true,
      });
      if (videoRef.current) {
        videoRef.current.srcObject = stream;
        await videoRef.current.play();
      }
      setStreaming(true);
    } catch (e) {
      setErr(String(e));
    }
  };

  const playTone = (freq: number, ms: number) => {
    if (!audioBeep) return;
    try {
      const ctx = audioCtxRef.current ?? new AudioContext();
      audioCtxRef.current = ctx;
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.frequency.value = freq;
      gain.gain.value = 0.04;
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start();
      osc.stop(ctx.currentTime + ms / 1000);
    } catch {
      // Ignore audio errors on restricted systems
    }
  };

  useEffect(() => {
    if (!streaming || !golden) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;

    const tick = async () => {
      if (!active) return;
      const canvas = workCanvasRef.current;
      if (canvas && videoRef.current && videoRef.current.readyState >= 2) {
        const ctx = canvas.getContext("2d");
        if (ctx) {
          ctx.drawImage(videoRef.current, 0, 0, 640, 480);
          const dataUrl = canvas.toDataURL("image/jpeg", 0.78);
          try {
            const res = await api.scoreLiveFrameB64(
              record.profile.id,
              side,
              mode,
              dataUrl
            );
            if (active) {
              setScore(res);
              if (res.quality.passed) playTone(880, 90);
              else if (res.quality.confidence_score > 45) playTone(440, 45);
            }
          } catch {
            // Transient frame errors ignored
          }
        }
      }
      if (active) timer = setTimeout(tick, 450);
    };

    timer = setTimeout(tick, 250);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });

  const roi = record.profile.board_roi;
  const quad = score?.board_quad_norm;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
        <select
          value={deviceId}
          onChange={(e) => setDeviceId(e.target.value)}
          style={{ background: "var(--card)", color: "var(--text)", border: "1px solid var(--border)", padding: "6px 8px", borderRadius: 6 }}
        >
          {devices.length === 0 && <option value="">{t.noCameraOption}</option>}
          {devices.map((d, idx) => (
            <option key={d.deviceId || idx} value={d.deviceId}>
              {d.label || `${t.cameraPrefix} ${idx + 1}`}
            </option>
          ))}
        </select>

        {!streaming ? (
          <button className="btn btn-primary" disabled={!golden} onClick={startCamera}>
            {t.startUvcBtn}
          </button>
        ) : (
          <button className="btn btn-danger" onClick={stopCamera}>
            {t.stopUvcBtn}
          </button>
        )}

        <button
          className={`btn ${mode === "fixed" ? "btn-active" : ""}`}
          onClick={() => onModeChange("fixed")}
        >
          {t.fixed}
        </button>
        <button
          className={`btn ${mode === "handheld" ? "btn-active" : ""}`}
          onClick={() => onModeChange("handheld")}
        >
          {t.handheld}
        </button>

        <label style={{ fontSize: 12, color: "var(--muted)", display: "flex", alignItems: "center", gap: 6 }}>
          {t.ghostLabel}
          <input
            type="range"
            min={0}
            max={1}
            step={0.05}
            value={ghostOpacity}
            onChange={(e) => setGhostOpacity(Number(e.target.value))}
          />
        </label>
        <label style={{ fontSize: 12, color: "var(--muted)", display: "flex", alignItems: "center", gap: 4 }}>
          <input
            type="checkbox"
            checked={audioBeep}
            onChange={(e) => setAudioBeep(e.target.checked)}
          />
          {t.audioChimeLabel}
        </label>
      </div>

      {err && <div className="banner-warn">{err}</div>}
      {!golden && <div className="banner-warn">{t.noGoldenLiveWarn}</div>}

      <div className="grid-2">
        <div className="card">
          <div className="viewer-wrap">
            <video
              ref={videoRef}
              muted
              playsInline
              style={{ display: streaming ? "block" : "none" }}
            />
            {golden && (
              <img
                src={golden.wireframe_url}
                alt="wireframe"
                style={{
                  position: "absolute",
                  inset: 0,
                  opacity: ghostOpacity,
                  pointerEvents: "none",
                }}
              />
            )}
            <svg
              viewBox="0 0 100 100"
              preserveAspectRatio="none"
              style={{ position: "absolute", inset: 0, width: "100%", height: "100%", pointerEvents: "none" }}
            >
              <rect
                x={roi.x * 100}
                y={roi.y * 100}
                width={roi.w * 100}
                height={roi.h * 100}
                fill="none"
                stroke="#22c55e"
                strokeWidth="0.6"
                strokeDasharray="2 1.5"
              />
              {quad && (
                <polygon
                  points={quad.map((p) => `${p[0] * 100},${p[1] * 100}`).join(" ")}
                  fill="none"
                  stroke={score?.quality.passed ? "#4ade80" : "#f59e0b"}
                  strokeWidth="0.9"
                />
              )}
            </svg>
          </div>
          <canvas ref={workCanvasRef} width={640} height={480} style={{ display: "none" }} />
        </div>

        <div className="card">
          <h3>
            {t.liveTelemetryTitle}
            {score && (
              <span className={`pill ${score.quality.passed ? "pill-ok" : "pill-warn"}`}>
                {score.quality.confidence_score.toFixed(0)}%
              </span>
            )}
          </h3>
          {score ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 13 }}>
              <div className={score.quality.passed ? "banner-info" : "banner-warn"}>
                <b>{score.quality.passed ? t.liveLockedTitle : t.liveAdjustTitle}</b>
                <br />
                {formatGuidance(score.quality.guidance, locale).join(" · ")}
              </div>
              <div style={{ color: "var(--muted)", fontSize: 12, lineHeight: 1.7 }}>
                {t.inliersLabel}: <b>{score.quality.inliers}</b> · {t.reprojLabel}:{" "}
                <b>{score.quality.mean_reproj_err_px.toFixed(2)} px</b>
                <br />
                {t.scaleLabel}: <b>{score.quality.scale_factor.toFixed(3)}x</b> ·{" "}
                {t.liveTiltLabel}: <b>{score.quality.rotation_deg.toFixed(1)}°</b> ·{" "}
                {t.liveShiftLabel}: <b>{score.quality.center_shift_px.toFixed(1)} px</b>
              </div>
            </div>
          ) : (
            <div style={{ color: "var(--muted)", fontSize: 13 }}>{t.livePrompt}</div>
          )}
        </div>
      </div>
    </div>
  );
}
