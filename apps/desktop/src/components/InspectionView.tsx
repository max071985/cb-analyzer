import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import {
  formatAnomalyHints,
  formatGlobalShiftWarning,
  formatGuidance,
  formatPolarity,
  formatSeverity,
  formatSide,
  formatThroughBoardSummary,
  useI18n,
} from "../i18n";
import type {
  AlignmentMode,
  AnalysisReport,
  BoardSide,
  InspectionPayload,
  InspectionRecord,
  ProfileRecord,
  ThroughBoardMatch,
} from "../types";

type ViewTab = "overlay" | "delta" | "uut_thermal" | "gold_thermal" | "split";

interface Props {
  record: ProfileRecord;
  side: BoardSide;
  mode: AlignmentMode;
  onSideChange: (s: BoardSide) => void;
  onModeChange: (m: AlignmentMode) => void;
}

export function InspectionView({
  record,
  side,
  mode,
  onSideChange,
  onModeChange,
}: Props) {
  const { locale, t } = useI18n();
  const [payload, setPayload] = useState<InspectionPayload | null>(null);
  const [frontReport, setFrontReport] = useState<AnalysisReport | null>(null);
  const [backReport, setBackReport] = useState<AnalysisReport | null>(null);
  const [throughMatches, setThroughMatches] = useState<ThroughBoardMatch[]>([]);
  const [history, setHistory] = useState<InspectionRecord[]>([]);
  const [tab, setTab] = useState<ViewTab>("overlay");
  const [splitPct, setSplitPct] = useState<number>(50);
  const [hoverHud, setHoverHud] = useState<string>("");
  const [busy, setBusy] = useState<boolean>(false);
  const [message, setMessage] = useState<string>("");
  const [watchingDir, setWatchingDir] = useState<string | null>(null);
  const [soakRemaining, setSoakRemaining] = useState<number | null>(null);
  const [manualOpen, setManualOpen] = useState<boolean>(false);
  const [uutClicks, setUutClicks] = useState<[number, number][]>([]);
  const [goldClicks, setGoldClicks] = useState<[number, number][]>([]);

  useEffect(() => {
    api
      .listInspections(record.profile.id)
      .then(setHistory)
      .catch(() => setHistory([]));
  }, [record.profile.id, payload]);

  useEffect(() => {
    if (frontReport && backReport) {
      api.correlateSides(frontReport, backReport).then(setThroughMatches).catch(() => {});
    }
  }, [frontReport, backReport]);

  useEffect(() => {
    if (soakRemaining === null || soakRemaining <= 0) return;
    const timer = setTimeout(() => setSoakRemaining((s) => (s ? s - 1 : 0)), 1000);
    return () => clearTimeout(timer);
  }, [soakRemaining]);

  const runFile = async (filePath: string) => {
    setBusy(true);
    setMessage("");
    try {
      const res = await api.runInspectionFromPath(
        record.profile.id,
        side,
        mode,
        filePath
      );
      setPayload(res);
      if (side === "front") setFrontReport(res.report);
      else setBackReport(res.report);
    } catch (e) {
      setMessage(`${t.inspectErrorPrefix} ${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<string>("flir-file-detected", (ev) => {
      if (ev.payload) {
        setMessage(`${t.autoIngestMsg} ${ev.payload}`);
        void runFile(ev.payload);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  });

  const handleOpenUut = async () => {
    const file = await api.pickJpegFile(`${t.pickUutTitle} (${formatSide(side, locale)})`);
    if (file) await runFile(file);
  };

  const handleToggleWatch = async () => {
    if (watchingDir) {
      await api.stopWatchFolder();
      setWatchingDir(null);
      setMessage(t.stoppedWatchMsg);
    } else {
      const dir = await api.pickDirectory(t.pickWatchTitle);
      if (!dir) return;
      await api.startWatchFolder(dir);
      setWatchingDir(dir);
      setMessage(`${t.watchingFolderMsg} ${dir}`);
    }
  };

  const handleExportHtml = async () => {
    const dir = await api.pickDirectory(t.pickExportHtmlTitle);
    if (!dir) return;
    const out = await api.exportHtmlReport(dir);
    setMessage(`${t.exportedHtmlMsg} ${out}`);
  };

  const handleMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!payload) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const nx = Math.max(0, Math.min(0.999, (e.clientX - rect.left) / rect.width));
    const ny = Math.max(0, Math.min(0.999, (e.clientY - rect.top) / rect.height));
    const tx = Math.floor(nx * payload.thermal_width);
    const ty = Math.floor(ny * payload.thermal_height);
    const idx = ty * payload.thermal_width + tx;
    const u = payload.aligned_uut_temp_c[idx];
    const g = payload.golden_temp_c[idx];
    const env = payload.env_delta_map[idx];
    const zone = record.profile.functional_zones.find(
      (z) =>
        z.side === side &&
        nx >= z.rect.x &&
        nx <= z.rect.x + z.rect.w &&
        ny >= z.rect.y &&
        ny <= z.rect.y + z.rect.h
    );
    const uStr = Number.isFinite(u) ? `${u.toFixed(1)}°C` : t.hudOob;
    const gStr = Number.isFinite(g) ? `${g.toFixed(1)}°C` : t.hudOob;
    const dStr =
      Number.isFinite(u) && Number.isFinite(g)
        ? `${(u - g >= 0 ? "+" : "") + (u - g).toFixed(1)}°C`
        : "--";
    const eStr = Number.isFinite(env)
      ? `${(env >= 0 ? "+" : "") + env.toFixed(1)}°C`
      : "--";
    setHoverHud(
      `(${tx},${ty}) | ${t.hudUut}: ${uStr} | ${t.hudGold}: ${gStr} | ${t.hudRaw}: ${dStr} | ${t.hudEnv}: ${eStr}${zone ? ` | ${t.hudZone}: ${zone.name}` : ""}`
    );
  };

  const hasGolden =
    side === "front" ? Boolean(record.golden_front_file) : Boolean(record.golden_back_file);

  const applyManual = async () => {
    if (uutClicks.length !== 4 || goldClicks.length !== 4) return;
    setBusy(true);
    try {
      const res = await api.runManualAlignment(uutClicks, goldClicks);
      setPayload(res);
      if (side === "front") setFrontReport(res.report);
      else setBackReport(res.report);
      setManualOpen(false);
      setUutClicks([]);
      setGoldClicks([]);
    } catch (e) {
      setMessage(`${t.manualAlignErrorPrefix} ${String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
        <button
          className={`btn ${side === "front" ? "btn-active" : ""}`}
          onClick={() => onSideChange("front")}
        >
          {t.front}
        </button>
        <button
          className={`btn ${side === "back" ? "btn-active" : ""}`}
          onClick={() => onSideChange("back")}
        >
          {t.back}
        </button>
        <span style={{ color: "var(--muted)", fontSize: 12, marginLeft: 6 }}>
          {t.modeLabel}
        </span>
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

        <button
          className="btn btn-primary"
          disabled={!hasGolden || busy}
          onClick={handleOpenUut}
        >
          {busy ? t.analyzingBtn : t.openFlirBtn}
        </button>
        <button className="btn" disabled={!hasGolden} onClick={handleToggleWatch}>
          {watchingDir ? t.stopWatchBtn : t.watchFolderBtn}
        </button>
        <button
          className="btn"
          onClick={() => setSoakRemaining(record.profile.soak_time_s)}
        >
          {soakRemaining !== null && soakRemaining > 0
            ? `${t.soakPrefix} ${soakRemaining}s`
            : soakRemaining === 0
            ? t.soakDone
            : `${t.startSoak} (${record.profile.soak_time_s}s)`}
        </button>
        <button className="btn" disabled={!payload} onClick={() => setManualOpen(true)}>
          {t.manual4PtBtn}
        </button>
        <button className="btn" disabled={!payload} onClick={handleExportHtml}>
          {t.exportHtmlBtn}
        </button>
      </div>

      {!hasGolden && (
        <div className="banner-warn">
          {t.noGoldenWarnPrefix} <b>{formatSide(side, locale)}</b>. {t.noGoldenWarnSuffix}
        </div>
      )}
      {message && <div className="banner-info">{message}</div>}
      {payload?.report.stats.global_shift_warning && (
        <div className="banner-warn">
          {formatGlobalShiftWarning(payload.report.stats.raw_delta_median_c, locale)}
        </div>
      )}
      {throughMatches.length > 0 && (
        <div className="banner-info">
          <b>
            {t.throughBoardTitle} ({throughMatches.length}):
          </b>{" "}
          {formatThroughBoardSummary(throughMatches[0], locale)}
        </div>
      )}

      {payload ? (
        <div className="grid-2">
          <div className="card">
            <div className="tabs">
              {(
                [
                  ["overlay", t.viewOverlay],
                  ["delta", t.viewDelta],
                  ["uut_thermal", t.viewUutThermal],
                  ["gold_thermal", t.viewGoldThermal],
                  ["split", t.viewSplit],
                ] as [ViewTab, string][]
              ).map(([k, lbl]) => (
                <button
                  key={k}
                  className={`btn ${tab === k ? "btn-active" : ""}`}
                  onClick={() => setTab(k)}
                >
                  {lbl}
                </button>
              ))}
            </div>

            <div className="viewer-wrap" onMouseMove={handleMouseMove}>
              {tab === "overlay" && <img src={payload.overlay_rgb_url} alt="overlay" />}
              {tab === "delta" && <img src={payload.delta_map_url} alt="delta" />}
              {tab === "uut_thermal" && <img src={payload.uut_thermal_url} alt="uut" />}
              {tab === "gold_thermal" && <img src={payload.golden_thermal_url} alt="gold" />}
              {tab === "split" && (
                <>
                  <img src={payload.uut_thermal_url} alt="uut" />
                  <img
                    src={payload.golden_thermal_url}
                    alt="gold"
                    style={{
                      position: "absolute",
                      inset: 0,
                      clipPath: `inset(0 ${100 - splitPct}% 0 0)`,
                    }}
                  />
                  <div
                    style={{
                      position: "absolute",
                      top: 0,
                      bottom: 0,
                      left: `${splitPct}%`,
                      width: 2,
                      background: "#38bdf8",
                    }}
                  />
                </>
              )}
            </div>

            {tab === "split" && (
              <input
                type="range"
                min={5}
                max={95}
                value={splitPct}
                onChange={(e) => setSplitPct(Number(e.target.value))}
                style={{ width: "100%", marginTop: 8 }}
              />
            )}

            <div className="hud-bar">
              <span>{hoverHud || t.hoverDefault}</span>
              <span>
                {t.hudScale}: {payload.t_min.toFixed(1)}–{payload.t_max.toFixed(1)}°C
              </span>
            </div>
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div className="card">
              <h3>
                {t.alignQualityTitle}
                <span className={`pill ${payload.report.alignment.passed ? "pill-ok" : "pill-warn"}`}>
                  {payload.report.alignment.confidence_score.toFixed(1)}%{" "}
                  {payload.report.alignment.passed ? t.alignLockedBadge : t.alignCheckBadge}
                </span>
              </h3>
              <div style={{ fontSize: 12, color: "var(--muted)", lineHeight: 1.6 }}>
                {t.inliersLabel}:{" "}
                <b>
                  {payload.report.alignment.inliers}/{payload.report.alignment.raw_matches}
                </b>{" "}
                · {t.reprojLabel}:{" "}
                <b>{payload.report.alignment.mean_reproj_err_px.toFixed(2)} px</b> ·{" "}
                {t.scaleLabel}:{" "}
                <b>{payload.report.alignment.scale_factor.toFixed(3)}x</b> ·{" "}
                {t.irPolishLabel}:{" "}
                <b>
                  ({payload.report.alignment.thermal_polish_px[0]},{" "}
                  {payload.report.alignment.thermal_polish_px[1]}) px
                </b>
                <br />
                {formatGuidance(payload.report.alignment.guidance, locale).join(" · ")}
              </div>
            </div>

            <div className="card">
              <h3>
                {t.anomaliesTitle} ({payload.report.anomalies.length})
              </h3>
              <div className="anom-list">
                {payload.report.anomalies.length === 0 && (
                  <div className="pill pill-ok">{t.noAnomalies}</div>
                )}
                {payload.report.anomalies.map((a) => (
                  <div key={a.id} className="anom-card">
                    <div className="anom-head">
                      <span>
                        #{a.id}{" "}
                        <span className={`pill ${a.polarity === "hot" ? "pill-hot" : "pill-cold"}`}>
                          {formatPolarity(a.polarity, locale)} · {formatSeverity(a.severity, locale)}
                        </span>
                      </span>
                      <span>
                        {a.peak_env_delta_c >= 0 ? "+" : ""}
                        {a.peak_env_delta_c.toFixed(1)}°C
                      </span>
                    </div>
                    <div className="anom-hints">
                      {t.hudUut}: <b>{a.peak_uut_c.toFixed(1)}°C</b> · {t.vsGold}:{" "}
                      <b>{a.peak_gold_c.toFixed(1)}°C</b> · {t.areaLabel}: {a.area_px} px
                      {a.matched_zones.length > 0 && (
                        <div>
                          {t.zonesLabel}: <b>{a.matched_zones.join(", ")}</b>
                        </div>
                      )}
                      {formatAnomalyHints(
                        a,
                        payload.report.stats.raw_delta_median_c,
                        locale
                      ).map((h, idx) => (
                        <div key={idx}>• {h}</div>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </div>

            {history.length > 0 && (
              <div className="card">
                <h3>
                  {t.recentInspections} ({history.length})
                </h3>
                <div style={{ fontSize: 12, color: "var(--muted)", display: "flex", flexDirection: "column", gap: 4, maxHeight: 130, overflowY: "auto" }}>
                  {history.slice(0, 6).map((h) => (
                    <div key={h.id} style={{ display: "flex", justifyContent: "space-between" }}>
                      <span>
                        {h.report.uut_source} ({formatSide(h.side, locale)})
                      </span>
                      <span>
                        {h.report.anomalies.length} {t.anomaliesCountWord}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>
      ) : (
        <div className="card" style={{ padding: 28, textAlign: "center", color: "var(--muted)" }}>
          {t.emptyInspectPrompt}
        </div>
      )}

      {manualOpen && payload && (
        <div className="modal-backdrop">
          <div className="modal-box">
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <h3 style={{ margin: 0 }}>{t.manualModalTitle}</h3>
              <div style={{ display: "flex", gap: 8 }}>
                <button
                  className="btn"
                  onClick={() => {
                    setUutClicks([]);
                    setGoldClicks([]);
                  }}
                >
                  {t.resetPointsBtn}
                </button>
                <button
                  className="btn btn-primary"
                  disabled={uutClicks.length !== 4 || goldClicks.length !== 4}
                  onClick={applyManual}
                >
                  {t.apply4PtBtn}
                </button>
                <button className="btn" onClick={() => setManualOpen(false)}>
                  {t.cancelBtn}
                </button>
              </div>
            </div>
            <div className="banner-info">{t.manualModalHint}</div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
              <div>
                <div className="section-label">
                  {t.uutRgbLabel} ({uutClicks.length}/4)
                </div>
                <div
                  className="viewer-wrap"
                  style={{ cursor: "crosshair" }}
                  onClick={(e) => {
                    if (uutClicks.length >= 4) return;
                    const r = e.currentTarget.getBoundingClientRect();
                    setUutClicks([
                      ...uutClicks,
                      [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height],
                    ]);
                  }}
                >
                  <img src={payload.uut_fov_rgb_url} alt="uut-fov" />
                  {uutClicks.map((p, i) => (
                    <div
                      key={i}
                      style={{
                        position: "absolute",
                        left: `${p[0] * 100}%`,
                        top: `${p[1] * 100}%`,
                        width: 14,
                        height: 14,
                        marginLeft: -7,
                        marginTop: -7,
                        borderRadius: "50%",
                        background: "#f97316",
                        border: "2px solid #fff",
                        fontSize: 9,
                        textAlign: "center",
                        lineHeight: "10px",
                      }}
                    >
                      {i + 1}
                    </div>
                  ))}
                </div>
              </div>
              <div>
                <div className="section-label">
                  {t.goldenRgbLabel} ({goldClicks.length}/4)
                </div>
                <div
                  className="viewer-wrap"
                  style={{ cursor: "crosshair" }}
                  onClick={(e) => {
                    if (goldClicks.length >= 4) return;
                    const r = e.currentTarget.getBoundingClientRect();
                    setGoldClicks([
                      ...goldClicks,
                      [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height],
                    ]);
                  }}
                >
                  <img src={payload.golden_fov_rgb_url} alt="gold-fov" />
                  {goldClicks.map((p, i) => (
                    <div
                      key={i}
                      style={{
                        position: "absolute",
                        left: `${p[0] * 100}%`,
                        top: `${p[1] * 100}%`,
                        width: 14,
                        height: 14,
                        marginLeft: -7,
                        marginTop: -7,
                        borderRadius: "50%",
                        background: "#22c55e",
                        border: "2px solid #fff",
                        fontSize: 9,
                        textAlign: "center",
                        lineHeight: "10px",
                      }}
                    >
                      {i + 1}
                    </div>
                  ))}
                </div>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
