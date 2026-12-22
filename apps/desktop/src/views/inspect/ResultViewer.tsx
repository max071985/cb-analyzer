import { memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, type KeyboardEvent, type PointerEvent as RPointerEvent, type Ref } from "react";
import { renderInspectionPreviewSnapshot } from "../../snapshot";
import { IconButton, Segmented } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { pixelChecked } from "../../state/results";
import type { BoardProfile, BoardSide, BoardZone, InspectionPayload, ThermalAnomaly } from "../../types";
import { isNum, useFmt } from "./format";
import { DIFFERENCE_GRADIENT, DIFFERENCE_LIMIT_C, IRONBOW_GRADIENT } from "./palette";
import { strings } from "./strings";
import styles from "./ResultViewer.module.css";

export type Layer = "heat" | "difference" | "thermal" | "reference" | "compare";
export const LAYERS: Layer[] = ["heat", "difference", "thermal", "reference", "compare"];

const MIN_Z = 1;
const MAX_Z = 8;
const SELECT_MAX_Z = 3;
const DRAG_PX = 4;

interface VP {
  x: number;
  y: number;
  z: number;
}

export interface ResultViewerHandle {
  captureSnapshot(): Promise<HTMLCanvasElement>;
}

export interface ResultViewerProps {
  payload: InspectionPayload;
  zones: BoardZone[];
  /** Settings the result was made with: says which pixels were compared. */
  profile: BoardProfile;
  side: BoardSide;
  layer: Layer;
  onLayerChange: (l: Layer) => void;
  selectedId: number | null;
  hoverId: number | null;
  onSelect: (id: number | null) => void;
  onHover: (id: number | null) => void;
  onSaveSnapshot?: () => void;
  dim?: boolean;
  ref?: Ref<ResultViewerHandle>;
}

const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

export function ResultViewer({ payload, zones, profile, side, layer, onLayerChange, selectedId, hoverId, onSelect, onHover, onSaveSnapshot, dim, ref }: ResultViewerProps) {
  const s = useStrings(strings);
  const fmt = useFmt();
  const fmtRef = useRef(fmt);
  fmtRef.current = fmt;
  const sRef = useRef(s);
  sRef.current = s;

  const stage = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const world = useRef<HTMLDivElement>(null);
  const resetChip = useRef<HTMLButtonElement>(null);
  const chip = useRef<HTMLDivElement>(null);
  const goldImg = useRef<HTMLImageElement>(null);
  const divider = useRef<HTMLDivElement>(null);
  const vp = useRef<VP>({ x: 0, y: 0, z: 1 });
  const anim = useRef(0);
  const pct = useRef(50);
  const gesture = useRef<{ id: number; sx: number; sy: number; vx: number; vy: number; moved: boolean } | null>(null);
  const raf = useRef(0);
  const lastPtr = useRef<{ x: number; y: number } | null>(null);

  const { thermal_width: tw, thermal_height: th } = payload;
  const anomalies = payload.report.anomalies;
  const sorted = useMemo(() => [...anomalies].sort((a, b) => boxArea(b) - boxArea(a)), [anomalies]);

  useImperativeHandle(
    ref,
    () => ({
      captureSnapshot: () =>
        renderInspectionPreviewSnapshot({
          payload,
          layer,
          comparePct: pct.current,
          labels: { reference: sRef.current.reference, capture: sRef.current.capture },
        }),
    }),
    [payload, layer],
  );

  // ---- viewport ------------------------------------------------------------------------
  const clamp = useCallback((v: VP): VP => {
    const W = frame.current?.offsetWidth ?? 0;
    const H = frame.current?.offsetHeight ?? 0;
    const z = Math.min(MAX_Z, Math.max(MIN_Z, v.z));
    return { z, x: Math.min(0, Math.max(W - W * z, v.x)), y: Math.min(0, Math.max(H - H * z, v.y)) };
  }, []);

  const apply = useCallback(
    (v: VP) => {
      const c = clamp(v);
      vp.current = c;
      const w = world.current;
      if (w) {
        w.style.transform = `translate(${c.x}px, ${c.y}px) scale(${c.z})`;
        w.style.setProperty("--z", String(c.z));
      }
      const st = stage.current;
      if (st) {
        st.dataset.z = c.z.toFixed(3);
        if (c.z > 1.001) st.dataset.zoomed = "";
        else delete st.dataset.zoomed;
      }
      const chipEl = resetChip.current;
      if (chipEl) {
        chipEl.hidden = c.z <= 1.001;
        chipEl.textContent = `${c.z.toFixed(1)}×`;
      }
    },
    [clamp],
  );

  const cancelAnim = () => {
    if (anim.current) cancelAnimationFrame(anim.current);
    anim.current = 0;
  };

  const animateTo = useCallback(
    (t: VP, ms = 220) => {
      cancelAnim();
      const from = { ...vp.current };
      if (ms === 0 || reducedMotion()) return apply(t);
      const t0 = performance.now();
      const step = (now: number) => {
        const k = Math.min(1, (now - t0) / ms);
        const e = 1 - Math.pow(1 - k, 3);
        apply({ x: from.x + (t.x - from.x) * e, y: from.y + (t.y - from.y) * e, z: from.z + (t.z - from.z) * e });
        anim.current = k < 1 ? requestAnimationFrame(step) : 0;
      };
      anim.current = requestAnimationFrame(step);
    },
    [apply],
  );

  const reset = useCallback(() => animateTo({ x: 0, y: 0, z: 1 }), [animateTo]);

  useLayoutEffect(() => {
    apply({ x: 0, y: 0, z: 1 });
    // keep the view valid when the window is resized
    const ro = new ResizeObserver(() => apply(vp.current));
    if (frame.current) ro.observe(frame.current);
    return () => {
      ro.disconnect();
      cancelAnim();
    };
  }, [apply]);

  // zoom to the selected finding, zoom out when deselected
  const prevSel = useRef<number | null>(null);
  useEffect(() => {
    const a = anomalies.find((x) => x.id === selectedId);
    if (a && frame.current) {
      const W = frame.current.offsetWidth;
      const H = frame.current.offsetHeight;
      const [x0, y0, x1, y1] = a.bbox_thermal;
      const bw = ((x1 - x0 + 1) / tw) * W;
      const bh = ((y1 - y0 + 1) / th) * H;
      const z = Math.min(SELECT_MAX_Z, Math.max(1, Math.min(W / (bw * 2.6), H / (bh * 2.6))));
      const cx = (((x0 + x1 + 1) / 2) / tw) * W;
      const cy = (((y0 + y1 + 1) / 2) / th) * H;
      animateTo({ z, x: W / 2 - cx * z, y: H / 2 - cy * z });
    } else if (prevSel.current !== null) {
      reset();
    }
    prevSel.current = a ? selectedId : null;
  }, [selectedId, anomalies, tw, th, animateTo, reset]);

  // wheel zoom toward the cursor (native listener: React's is passive)
  useEffect(() => {
    const el = stage.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if ((e.target as HTMLElement).closest("[data-nopan]")) return;
      const f = frame.current;
      if (!f) return;
      e.preventDefault();
      cancelAnim();
      const r = f.getBoundingClientRect();
      const cx = e.clientX - r.left;
      const cy = e.clientY - r.top;
      const v = vp.current;
      const dy = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
      const nz = Math.min(MAX_Z, Math.max(MIN_Z, v.z * Math.exp(-dy * 0.0015)));
      const k = nz / v.z;
      apply({ z: nz, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k });
      scheduleReadout();
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [apply]);

  // ---- cursor readout (no React renders) -------------------------------------------------
  const updateReadout = useCallback(() => {
    raf.current = 0;
    const c = chip.current;
    const w = world.current;
    const st = stage.current;
    const p = lastPtr.current;
    if (!c || !w || !st) return;
    if (!p) {
      c.hidden = true;
      return;
    }
    const r = w.getBoundingClientRect();
    if (p.x < r.left || p.x >= r.right || p.y < r.top || p.y >= r.bottom) {
      c.hidden = true;
      return;
    }
    const f = frame.current!.getBoundingClientRect();
    if (p.x < f.left || p.x >= f.right || p.y < f.top || p.y >= f.bottom) {
      c.hidden = true;
      return;
    }
    const nx = (p.x - r.left) / r.width;
    const ny = (p.y - r.top) / r.height;
    const px = Math.min(tw - 1, Math.max(0, Math.floor(nx * tw)));
    const py = Math.min(th - 1, Math.max(0, Math.floor(ny * th)));
    const idx = py * tw + px;
    const u = payload.aligned_uut_temp_c[idx];
    const g = payload.golden_temp_c[idx];
    const env = payload.env_delta_map[idx];
    const F = fmtRef.current;
    const S = sRef.current;
    const set = (k: string, v: string) => {
      const el = c.querySelector<HTMLElement>(`[data-r="${k}"]`);
      if (el) el.textContent = v;
    };
    c.dataset.px = `${px},${py}`;
    if (!isNum(u)) {
      c.dataset.outside = "";
      delete c.dataset.cap;
      set("cap", `${S.outside} · ${S.notChecked}`);
    } else {
      delete c.dataset.outside;
      c.dataset.cap = String(u);
      set("cap", F.temp(u));
      set("ref", isNum(g) ? F.temp(g) : "—");
      set("diff", isNum(g) ? F.delta(u - g) : "—");
      // 0.0 would read as "no difference" where nothing was compared
      const checked = pixelChecked(px, py, tw, th, u, g, profile, side);
      set("env", !checked ? S.notChecked : isNum(env) ? F.delta(env) : "—");
    }
    const zone = zonesRef.current.find((z) => nx >= z.rect.x && nx <= z.rect.x + z.rect.w && ny >= z.rect.y && ny <= z.rect.y + z.rect.h);
    set("zone", zone ? zone.name : "");
    const zoneRow = c.querySelector<HTMLElement>("[data-zone-row]");
    if (zoneRow) zoneRow.hidden = !zone || !isNum(u);
    c.hidden = false;
    const sr = st.getBoundingClientRect();
    const cw = c.offsetWidth;
    const ch = c.offsetHeight;
    let x = p.x - sr.left + 18;
    let y = p.y - sr.top + 18;
    if (x + cw > sr.width - 8) x = p.x - sr.left - 18 - cw;
    if (y + ch > sr.height - 8) y = p.y - sr.top - 18 - ch;
    c.style.transform = `translate(${Math.max(4, x)}px, ${Math.max(4, y)}px)`;
  }, [payload, tw, th, profile, side]);

  const zonesRef = useRef<BoardZone[]>([]);
  zonesRef.current = useMemo(() => zones.filter((z) => z.side === side), [zones, side]);

  const scheduleReadout = () => {
    if (!raf.current) raf.current = requestAnimationFrame(updateReadout);
  };
  useEffect(() => () => cancelAnimationFrame(raf.current), []);

  // ---- pointer gestures ----------------------------------------------------------------
  const onPointerDown = (e: RPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("[data-nopan]")) return;
    cancelAnim();
    gesture.current = { id: e.pointerId, sx: e.clientX, sy: e.clientY, vx: vp.current.x, vy: vp.current.y, moved: false };
  };
  const onPointerMove = (e: RPointerEvent<HTMLDivElement>) => {
    const g = gesture.current;
    if (g && g.id === e.pointerId) {
      if (!g.moved && Math.hypot(e.clientX - g.sx, e.clientY - g.sy) > DRAG_PX) {
        g.moved = true;
        stage.current?.setPointerCapture(e.pointerId);
        stage.current!.dataset.panning = "";
        if (chip.current) chip.current.hidden = true;
      }
      if (g.moved) {
        apply({ z: vp.current.z, x: g.vx + (e.clientX - g.sx), y: g.vy + (e.clientY - g.sy) });
        return;
      }
    }
    if ((e.target as HTMLElement).closest("[data-nopan]")) {
      lastPtr.current = null;
    } else {
      lastPtr.current = { x: e.clientX, y: e.clientY };
    }
    scheduleReadout();
  };
  const endGesture = (e: RPointerEvent<HTMLDivElement>, cancelled: boolean) => {
    const g = gesture.current;
    if (!g || g.id !== e.pointerId) return;
    gesture.current = null;
    delete stage.current!.dataset.panning;
    if (g.moved) {
      if (stage.current?.hasPointerCapture(e.pointerId)) stage.current.releasePointerCapture(e.pointerId);
      return;
    }
    if (cancelled) return;
    // a click, not a drag
    const m = (e.target as HTMLElement).closest<HTMLElement>("[data-marker]");
    if (m) {
      const id = Number(m.dataset.marker);
      onSelect(id === selectedId ? null : id);
    } else {
      onSelect(null);
    }
  };
  const onPointerLeave = () => {
    lastPtr.current = null;
    if (chip.current) chip.current.hidden = true;
  };

  // ---- compare divider -------------------------------------------------------------------
  const setPct = useCallback((p: number) => {
    const v = Math.min(98, Math.max(2, p));
    pct.current = v;
    if (goldImg.current && goldImg.current.dataset.clip === "1") goldImg.current.style.clipPath = `inset(0 ${100 - v}% 0 0)`;
    const d = divider.current;
    if (d) {
      d.style.left = `${v}%`;
      d.setAttribute("aria-valuenow", String(Math.round(v)));
    }
  }, []);
  const dividerDrag = useRef(false);
  const onDividerDown = (e: RPointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    cancelAnim();
    dividerDrag.current = true;
    e.currentTarget.setPointerCapture(e.pointerId);
    if (chip.current) chip.current.hidden = true;
  };
  const onDividerMove = (e: RPointerEvent<HTMLDivElement>) => {
    if (!dividerDrag.current) return;
    const r = world.current!.getBoundingClientRect();
    setPct(((e.clientX - r.left) / r.width) * 100);
  };
  const onDividerUp = (e: RPointerEvent<HTMLDivElement>) => {
    dividerDrag.current = false;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };
  const onDividerKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 10 : 2;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") setPct(pct.current - step);
    else if (e.key === "ArrowRight" || e.key === "ArrowUp") setPct(pct.current + step);
    else if (e.key === "Home") setPct(2);
    else if (e.key === "End") setPct(98);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  useLayoutEffect(() => {
    setPct(pct.current);
  }, [layer, setPct]);

  // warm the decode cache so switching layers never flashes
  useEffect(() => {
    for (const u of [payload.blend_url, payload.delta_map_url, payload.uut_thermal_url, payload.golden_thermal_url]) {
      const i = new Image();
      i.src = u;
      i.decode().catch(() => {});
    }
  }, [payload]);

  const compare = layer === "compare";
  const layerOptions = useMemo(
    () => [
      { value: "heat" as Layer, label: s.heat, title: "1" },
      { value: "difference" as Layer, label: s.difference, title: "2" },
      { value: "thermal" as Layer, label: s.thermal, title: "3" },
      { value: "reference" as Layer, label: s.reference, title: "4" },
      { value: "compare" as Layer, label: s.compare, title: "5" },
    ],
    [s],
  );

  const legend =
    layer === "heat" ? null : layer === "difference" ? (
      <Legend gradient={DIFFERENCE_GRADIENT} min={`−${DIFFERENCE_LIMIT_C}`} max={`+${DIFFERENCE_LIMIT_C}`} unit="°C" label={s.legendDifference} />
    ) : (
      <Legend gradient={IRONBOW_GRADIENT} min={fmt.temp(payload.t_min, false)} max={fmt.temp(payload.t_max, false)} unit="°C" label={s.legendThermal} />
    );

  return (
    <div
      ref={stage}
      className={cx(styles.stage, dim && styles.dim)}
      data-testid="stage"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={(e) => endGesture(e, false)}
      onPointerCancel={(e) => endGesture(e, true)}
      onPointerLeave={onPointerLeave}
      onDoubleClick={(e) => {
        if (!(e.target as HTMLElement).closest("[data-nopan]")) {
          reset();
          onSelect(null);
        }
      }}
    >
      <div ref={frame} className={styles.frame}>
        <div ref={world} className={styles.world}>
          <Img src={payload.blend_url} on={layer === "heat"} testid="img-heat" />
          <Img src={payload.delta_map_url} on={layer === "difference"} testid="img-difference" />
          <Img src={payload.uut_thermal_url} on={layer === "thermal" || compare} testid="img-thermal" />
          <img
            ref={goldImg}
            src={payload.golden_thermal_url}
            alt=""
            draggable={false}
            data-testid="img-reference"
            data-clip={compare ? "1" : "0"}
            className={cx(styles.img, (layer === "reference" || compare) && styles.on)}
            style={{ clipPath: compare ? `inset(0 ${100 - pct.current}% 0 0)` : "none" }}
          />

          <svg className={cx(styles.markers, compare && styles.hidden)} viewBox={`0 0 ${tw} ${th}`} preserveAspectRatio="none" aria-hidden="true">
            {sorted.map((a) => {
              const [x0, y0, x1, y1] = a.bbox_thermal;
              const state = a.id === selectedId ? "selected" : a.id === hoverId ? "hover" : selectedId !== null ? "faded" : "idle";
              return (
                <g key={a.id} data-marker={a.id} data-state={state} data-polarity={a.polarity}>
                  <rect className={styles.halo} x={x0} y={y0} width={x1 - x0 + 1} height={y1 - y0 + 1} />
                  <rect className={styles.box} x={x0} y={y0} width={x1 - x0 + 1} height={y1 - y0 + 1} />
                  <rect
                    className={styles.hit}
                    x={x0}
                    y={y0}
                    width={x1 - x0 + 1}
                    height={y1 - y0 + 1}
                    onPointerEnter={() => onHover(a.id)}
                    onPointerLeave={() => onHover(null)}
                  />
                </g>
              );
            })}
          </svg>
          <div className={cx(styles.tags, compare && styles.hidden)}>
            {sorted.map((a) => {
              const [x0, y0, , y1] = a.bbox_thermal;
              const flip = y0 / th < 0.08;
              const state = a.id === selectedId ? "selected" : a.id === hoverId ? "hover" : selectedId !== null ? "faded" : "idle";
              return (
                <button
                  key={a.id}
                  type="button"
                  tabIndex={-1}
                  aria-label={s.marker(a.id)}
                  className={styles.tag}
                  data-marker={a.id}
                  data-state={state}
                  data-polarity={a.polarity}
                  data-flip={flip ? "" : undefined}
                  style={{ left: `${(x0 / tw) * 100}%`, top: `${((flip ? y1 + 1 : y0) / th) * 100}%` }}
                  onPointerEnter={() => onHover(a.id)}
                  onPointerLeave={() => onHover(null)}
                >
                  {a.id}
                </button>
              );
            })}
          </div>

          {compare && (
            <div
              ref={divider}
              className={styles.divider}
              role="slider"
              tabIndex={0}
              aria-label={s.compareDivider}
              aria-orientation="horizontal"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(pct.current)}
              data-nopan
              data-testid="divider"
              style={{ left: `${pct.current}%` }}
              onPointerDown={onDividerDown}
              onPointerMove={onDividerMove}
              onPointerUp={onDividerUp}
              onPointerCancel={onDividerUp}
              onKeyDown={onDividerKey}
            >
              <span className={styles.grip} />
            </div>
          )}
        </div>

        {compare && (
          <>
            <span className={cx(styles.sideLabel, styles.left)}>{s.reference}</span>
            <span className={cx(styles.sideLabel, styles.right)}>{s.capture}</span>
          </>
        )}
      </div>

      <button ref={resetChip} type="button" hidden className={styles.resetChip} data-nopan title={s.resetView} aria-label={s.resetView} onClick={reset} />

      <div className={styles.layers} data-nopan>
        <Segmented label={s.layers} options={layerOptions} value={layer} onChange={onLayerChange} />
        {onSaveSnapshot && (
          <IconButton icon="camera" label={s.saveSnapshot} className={styles.snapBtn} onClick={onSaveSnapshot} />
        )}
      </div>
      {legend}

      <div ref={chip} hidden className={styles.readout} data-testid="readout" aria-hidden="true">
        <div className={styles.big} data-r="cap" />
        <dl className={styles.rows}>
          <dt>{s.reference}</dt>
          <dd data-r="ref" />
          <dt>{s.difference}</dt>
          <dd data-r="diff" />
          <dt>{s.beyondEnvelope}</dt>
          <dd data-r="env" />
        </dl>
        <div className={styles.zone} data-zone-row hidden data-r="zone" />
      </div>
    </div>
  );
}

const Img = memo(function Img({ src, on, testid }: { src: string; on: boolean; testid: string }) {
  return <img src={src} alt="" draggable={false} data-testid={testid} className={cx(styles.img, on && styles.on)} />;
});

function Legend({ gradient, min, max, unit, label }: { gradient: string; min: string; max: string; unit: string; label: string }) {
  return (
    <div className={styles.legend} data-nopan role="img" aria-label={`${label}: ${min} … ${max} ${unit}`}>
      <span>{max}</span>
      <span className={styles.bar} style={{ background: gradient.replace("to right", "to top") }} />
      <span>{min}</span>
      <span className={styles.unit}>{unit}</span>
    </div>
  );
}

function boxArea(a: ThermalAnomaly) {
  const [x0, y0, x1, y1] = a.bbox_thermal;
  return (x1 - x0 + 1) * (y1 - y0 + 1);
}
