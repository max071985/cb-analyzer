import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { formatSide, useI18n } from "../i18n";
import type {
  AlignmentMode,
  BoardProfile,
  BoardSide,
  BoardZone,
  GoldenPreviewPayload,
  ProfileRecord,
  RectNorm,
} from "../types";

type DrawTool = "roi" | "exclusion" | "functional";

interface Props {
  record: ProfileRecord | null;
  isNew: boolean;
  onClose: () => void;
  onSaved: (rec: ProfileRecord) => void;
  onDeleted: (id: string) => void;
}

function makeBlankProfile(): BoardProfile {
  return {
    id: `board-${Date.now().toString(36)}`,
    name: "New PCB Profile",
    revision: "Rev 1",
    alignment_mode: "handheld",
    soak_time_s: 60,
    expected_voltage_v: null,
    current_limit_a: null,
    emissivity_override: null,
    parallax_offset: [0, 0],
    board_roi: { x: 0.08, y: 0.18, w: 0.84, h: 0.66 },
    exclusion_zones: [],
    functional_zones: [],
    thresholds: {
      hot_abs_delta_c: 5.0,
      hot_rel_delta_c: 4.5,
      cold_abs_delta_c: -5.0,
      cold_rel_delta_c: -4.5,
      max_temp_alarm_c: 80.0,
      spatial_tolerance_px: 1,
      min_blob_pixels: 4,
    },
  };
}

export function ProfileEditorModal({
  record,
  isNew,
  onClose,
  onSaved,
  onDeleted,
}: Props) {
  const { locale, t } = useI18n();
  const [profile, setProfile] = useState<BoardProfile>(() =>
    record ? structuredClone(record.profile) : makeBlankProfile()
  );
  const [side, setSide] = useState<BoardSide>("front");
  const [tool, setTool] = useState<DrawTool>("roi");
  const [golden, setGolden] = useState<GoldenPreviewPayload | null>(null);
  const [status, setStatus] = useState<string>("");
  const [dragStart, setDragStart] = useState<[number, number] | null>(null);
  const [dragCurr, setDragCurr] = useState<[number, number] | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);

  useEffect(() => {
    if (!isNew && record) {
      api
        .getGoldenPreview(record.profile.id, side)
        .then(setGolden)
        .catch(() => setGolden(null));
    }
  }, [isNew, record, side]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);

    if (imgRef.current && golden) {
      ctx.drawImage(imgRef.current, 0, 0, canvas.width, canvas.height);
    } else {
      ctx.fillStyle = "#090d16";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.fillStyle = "#64748b";
      ctx.font = "14px sans-serif";
      ctx.fillText(t.canvasEmptyPrompt, 95, 240);
    }

    const drawRect = (r: RectNorm, stroke: string, fill: string, label?: string, dashed = false) => {
      const x = r.x * canvas.width;
      const y = r.y * canvas.height;
      const w = r.w * canvas.width;
      const h = r.h * canvas.height;
      ctx.save();
      if (dashed) ctx.setLineDash([6, 4]);
      ctx.fillStyle = fill;
      ctx.fillRect(x, y, w, h);
      ctx.strokeStyle = stroke;
      ctx.lineWidth = 2;
      ctx.strokeRect(x, y, w, h);
      if (label) {
        ctx.fillStyle = stroke;
        ctx.font = "bold 12px sans-serif";
        ctx.fillText(label, x + 4, Math.max(14, y - 4));
      }
      ctx.restore();
    };

    drawRect(profile.board_roi, "#22c55e", "rgba(34,197,94,0.08)", t.boardRoiLabel);
    for (const z of profile.exclusion_zones.filter((z) => z.side === side)) {
      drawRect(z.rect, "#ef4444", "rgba(239,68,68,0.16)", `${t.exclPrefix} ${z.name}`, true);
    }
    for (const z of profile.functional_zones.filter((z) => z.side === side)) {
      drawRect(z.rect, "#f59e0b", "rgba(245,158,11,0.12)", z.name);
    }

    if (dragStart && dragCurr) {
      const rx = Math.min(dragStart[0], dragCurr[0]);
      const ry = Math.min(dragStart[1], dragCurr[1]);
      const rw = Math.abs(dragCurr[0] - dragStart[0]);
      const rh = Math.abs(dragCurr[1] - dragStart[1]);
      const col = tool === "roi" ? "#22c55e" : tool === "exclusion" ? "#ef4444" : "#f59e0b";
      drawRect({ x: rx, y: ry, w: rw, h: rh }, col, "rgba(255,255,255,0.1)");
    }
  }, [golden, profile, side, dragStart, dragCurr, tool, t]);

  const toNorm = (e: React.MouseEvent<HTMLCanvasElement>): [number, number] => {
    const rect = e.currentTarget.getBoundingClientRect();
    return [
      Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)),
      Math.max(0, Math.min(1, (e.clientY - rect.top) / rect.height)),
    ];
  };

  const handleMouseUp = () => {
    if (!dragStart || !dragCurr) return;
    const x = Math.min(dragStart[0], dragCurr[0]);
    const y = Math.min(dragStart[1], dragCurr[1]);
    const w = Math.abs(dragCurr[0] - dragStart[0]);
    const h = Math.abs(dragCurr[1] - dragStart[1]);
    setDragStart(null);
    setDragCurr(null);
    if (w < 0.02 || h < 0.02) return;

    if (tool === "roi") {
      setProfile((p) => ({ ...p, board_roi: { x, y, w, h } }));
    } else if (tool === "exclusion") {
      const z: BoardZone = {
        id: `excl-${Date.now().toString(36)}`,
        name: `Mask ${profile.exclusion_zones.length + 1}`,
        side,
        rect: { x, y, w, h },
        component_class: "mask",
        notes: null,
      };
      setProfile((p) => ({ ...p, exclusion_zones: [...p.exclusion_zones, z] }));
    } else {
      const z: BoardZone = {
        id: `zone-${Date.now().toString(36)}`,
        name: `Block ${profile.functional_zones.length + 1}`,
        side,
        rect: { x, y, w, h },
        component_class: "IC / Power",
        notes: null,
      };
      setProfile((p) => ({ ...p, functional_zones: [...p.functional_zones, z] }));
    }
  };

  const handleSave = async () => {
    try {
      const saved = await api.saveProfile(profile);
      setStatus(t.savedProfileStatus);
      onSaved(saved);
    } catch (e) {
      setStatus(`Error: ${String(e)}`);
    }
  };

  const handleUploadGolden = async (targetSide: BoardSide) => {
    try {
      const file = await api.pickJpegFile(
        `${t.pickGoldenTitle} (${formatSide(targetSide, locale)})`
      );
      if (!file) return;
      await api.saveProfile(profile);
      const preview = await api.uploadGoldenFromPath(profile.id, targetSide, file);
      setSide(targetSide);
      setGolden(preview);
      onSaved(preview.record);
      setStatus(
        `${t.goldenLoaded} (${formatSide(targetSide, locale)}) ${t.loadedSuffix} (${preview.min_c.toFixed(1)}–${preview.max_c.toFixed(1)}°C).`
      );
    } catch (e) {
      setStatus(`Error: ${String(e)}`);
    }
  };

  return (
    <div className="modal-backdrop">
      <div className="modal-box">
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <h2 style={{ margin: 0, fontSize: 18 }}>
            {isNew ? t.createProfileTitle : `${t.editProfileTitle} ${profile.name}`}
          </h2>
          <div style={{ display: "flex", gap: 8 }}>
            {!isNew && (
              <button
                className="btn btn-danger"
                onClick={async () => {
                  await api.deleteProfile(profile.id);
                  onDeleted(profile.id);
                }}
              >
                {t.deleteBtn}
              </button>
            )}
            <button className="btn btn-primary" onClick={handleSave}>
              {t.saveProfileBtn}
            </button>
            <button className="btn" onClick={onClose}>
              {t.closeBtn}
            </button>
          </div>
        </div>

        {status && <div className="banner-info">{status}</div>}

        <div className="form-row">
          <label className="field">
            {t.fieldName}
            <input
              value={profile.name}
              onChange={(e) => setProfile({ ...profile, name: e.target.value })}
            />
          </label>
          <label className="field">
            {t.fieldRevision}
            <input
              value={profile.revision}
              onChange={(e) => setProfile({ ...profile, revision: e.target.value })}
            />
          </label>
          <label className="field">
            {t.fieldDefaultMode}
            <select
              value={profile.alignment_mode}
              onChange={(e) =>
                setProfile({ ...profile, alignment_mode: e.target.value as AlignmentMode })
              }
            >
              <option value="handheld">{t.handheld}</option>
              <option value="fixed">{t.fixed}</option>
            </select>
          </label>
          <label className="field">
            {t.fieldSoakTimer}
            <input
              type="number"
              value={profile.soak_time_s}
              onChange={(e) =>
                setProfile({ ...profile, soak_time_s: Number(e.target.value) || 60 })
              }
            />
          </label>
          <label className="field">
            {t.fieldHotRel}
            <input
              type="number"
              step="0.5"
              value={profile.thresholds.hot_rel_delta_c}
              onChange={(e) =>
                setProfile({
                  ...profile,
                  thresholds: {
                    ...profile.thresholds,
                    hot_rel_delta_c: Number(e.target.value) || 4.5,
                  },
                })
              }
            />
          </label>
          <label className="field">
            {t.fieldColdRel}
            <input
              type="number"
              step="0.5"
              value={profile.thresholds.cold_rel_delta_c}
              onChange={(e) =>
                setProfile({
                  ...profile,
                  thresholds: {
                    ...profile.thresholds,
                    cold_rel_delta_c: Number(e.target.value) || -4.5,
                  },
                })
              }
            />
          </label>
        </div>

        <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
          <button
            className={`btn ${side === "front" ? "btn-active" : ""}`}
            onClick={() => setSide("front")}
          >
            {t.frontSide}
          </button>
          <button
            className={`btn ${side === "back" ? "btn-active" : ""}`}
            onClick={() => setSide("back")}
          >
            {t.backSide}
          </button>
          <button className="btn" onClick={() => handleUploadGolden("front")}>
            {t.uploadGoldenFront}
          </button>
          <button className="btn" onClick={() => handleUploadGolden("back")}>
            {t.uploadGoldenBack}
          </button>
          <span style={{ color: "var(--muted)", fontSize: 12, marginLeft: 8 }}>
            {t.drawToolLabel}
          </span>
          <button
            className={`btn ${tool === "roi" ? "btn-active" : ""}`}
            onClick={() => setTool("roi")}
          >
            {t.toolRoi}
          </button>
          <button
            className={`btn ${tool === "exclusion" ? "btn-active" : ""}`}
            onClick={() => setTool("exclusion")}
          >
            {t.toolExclusion}
          </button>
          <button
            className={`btn ${tool === "functional" ? "btn-active" : ""}`}
            onClick={() => setTool("functional")}
          >
            {t.toolFunctional}
          </button>
        </div>

        <div style={{ display: "grid", gridTemplateColumns: "640px 1fr", gap: 14 }}>
          <div>
            {golden && (
              <img
                ref={imgRef}
                src={golden.clean_rgb_url}
                alt="hidden-ref"
                style={{ display: "none" }}
                onLoad={() => setDragCurr((c) => c)}
              />
            )}
            <canvas
              ref={canvasRef}
              width={640}
              height={480}
              style={{
                width: 640,
                height: 480,
                borderRadius: 6,
                border: "1px solid var(--border)",
                cursor: "crosshair",
              }}
              onMouseDown={(e) => {
                const p = toNorm(e);
                setDragStart(p);
                setDragCurr(p);
              }}
              onMouseMove={(e) => {
                if (dragStart) setDragCurr(toNorm(e));
              }}
              onMouseUp={handleMouseUp}
            />
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 8, maxHeight: 480, overflowY: "auto" }}>
            <div className="section-label">
              {t.zonesOn} {formatSide(side, locale)}
            </div>
            {profile.functional_zones
              .filter((z) => z.side === side)
              .map((z) => (
                <div key={z.id} className="anom-card" style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <input
                    style={{ flex: 1, background: "#1e293b", border: "1px solid var(--border)", color: "var(--text)", padding: "4px 6px", borderRadius: 4 }}
                    value={z.name}
                    onChange={(e) =>
                      setProfile((p) => ({
                        ...p,
                        functional_zones: p.functional_zones.map((fz) =>
                          fz.id === z.id ? { ...fz, name: e.target.value } : fz
                        ),
                      }))
                    }
                  />
                  <button
                    className="btn btn-danger"
                    onClick={() =>
                      setProfile((p) => ({
                        ...p,
                        functional_zones: p.functional_zones.filter((fz) => fz.id !== z.id),
                      }))
                    }
                  >
                    ×
                  </button>
                </div>
              ))}
            {profile.exclusion_zones
              .filter((z) => z.side === side)
              .map((z) => (
                <div key={z.id} className="anom-card" style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <span className="pill pill-hot">{t.maskBadge}</span>
                  <input
                    style={{ flex: 1, background: "#1e293b", border: "1px solid var(--border)", color: "var(--text)", padding: "4px 6px", borderRadius: 4 }}
                    value={z.name}
                    onChange={(e) =>
                      setProfile((p) => ({
                        ...p,
                        exclusion_zones: p.exclusion_zones.map((ez) =>
                          ez.id === z.id ? { ...ez, name: e.target.value } : ez
                        ),
                      }))
                    }
                  />
                  <button
                    className="btn btn-danger"
                    onClick={() =>
                      setProfile((p) => ({
                        ...p,
                        exclusion_zones: p.exclusion_zones.filter((ez) => ez.id !== z.id),
                      }))
                    }
                  >
                    ×
                  </button>
                </div>
              ))}
          </div>
        </div>
      </div>
    </div>
  );
}
