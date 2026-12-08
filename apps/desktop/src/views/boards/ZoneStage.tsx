import { useImperativeHandle, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent, type Ref } from "react";
import { cx } from "../../ui/cx";
import type { RectNorm } from "../../types";
import {
  clamp01,
  cornerPoint,
  isBigEnough,
  moveRect,
  rectFromPoints,
  resizeRect,
  type Corner,
  type Tool,
  type ZoneKey,
} from "./draft";
import styles from "./ZoneStage.module.css";

export interface StageShape {
  key: ZoneKey;
  kind: "roi" | "zone" | "mask";
  label: string;
  rect: RectNorm;
}

export interface ZoneStageHandle {
  /** Cancels a drag in progress. Returns true if there was one. */
  cancelDrag(): boolean;
  /** Moves keyboard focus to the image so arrow keys nudge and Delete removes the selection. */
  focus(): void;
}

export interface ZoneStageProps {
  src: string;
  alt: string;
  label: string;
  tool: Tool;
  shapes: StageShape[];
  selected: ZoneKey | null;
  onSelect(key: ZoneKey | null): void;
  onRect(key: ZoneKey, rect: RectNorm): void;
  onCreate(kind: "roi" | "zone" | "mask", rect: RectNorm): void;
  onRemove(key: ZoneKey): void;
  ref?: Ref<ZoneStageHandle>;
}

type Drag =
  | { kind: "draw"; tool: "roi" | "zone" | "mask"; x0: number; y0: number; x1: number; y1: number }
  | { kind: "move"; key: ZoneKey; start: RectNorm; x0: number; y0: number; rect: RectNorm }
  | { kind: "resize"; key: ZoneKey; corner: Corner; start: RectNorm; ox: number; oy: number; rect: RectNorm };

const CORNERS: Corner[] = ["nw", "ne", "sw", "se"];
const NUDGE = 0.005;
const NUDGE_BIG = 0.02;

const pct = (n: number) => `${n * 100}%`;

export function ZoneStage({ src, alt, label, tool, shapes, selected, onSelect, onRect, onCreate, onRemove, ref }: ZoneStageProps) {
  const frame = useRef<HTMLDivElement>(null);
  const dragRef = useRef<Drag | null>(null);
  const [drag, setDragState] = useState<Drag | null>(null);
  const [ratio, setRatio] = useState(4 / 3);

  const setDrag = (d: Drag | null) => {
    dragRef.current = d;
    setDragState(d);
  };

  useImperativeHandle(ref, () => ({
    cancelDrag() {
      if (!dragRef.current) return false;
      setDrag(null);
      return true;
    },
    focus() {
      frame.current?.focus({ preventScroll: true });
    },
  }));

  const point = (e: { clientX: number; clientY: number }): [number, number] => {
    const r = frame.current!.getBoundingClientRect();
    return [clamp01((e.clientX - r.left) / r.width), clamp01((e.clientY - r.top) / r.height)];
  };

  const find = (key: ZoneKey) => shapes.find((s) => s.key === key);

  const onDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || dragRef.current) return;
    const [x, y] = point(e);
    const el = e.target as HTMLElement;
    frame.current?.focus({ preventScroll: true });
    if (tool !== "select") {
      e.currentTarget.setPointerCapture(e.pointerId);
      setDrag({ kind: "draw", tool, x0: x, y0: y, x1: x, y1: y });
      return;
    }
    const handle = el.closest<HTMLElement>("[data-handle]");
    const zone = el.closest<HTMLElement>("[data-zone]");
    if (handle && selected) {
      const s = find(selected);
      if (!s) return;
      const corner = handle.dataset.handle as Corner;
      const [cx, cy] = cornerPoint(s.rect, corner);
      e.currentTarget.setPointerCapture(e.pointerId);
      setDrag({ kind: "resize", key: selected, corner, start: s.rect, ox: cx - x, oy: cy - y, rect: s.rect });
    } else if (zone) {
      const key = zone.dataset.zone as ZoneKey;
      const s = find(key);
      if (!s) return;
      onSelect(key);
      e.currentTarget.setPointerCapture(e.pointerId);
      setDrag({ kind: "move", key, start: s.rect, x0: x, y0: y, rect: s.rect });
    } else {
      onSelect(null);
    }
  };

  const onMove = (e: PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d) return;
    const [x, y] = point(e);
    if (d.kind === "draw") setDrag({ ...d, x1: x, y1: y });
    else if (d.kind === "move") setDrag({ ...d, rect: moveRect(d.start, x - d.x0, y - d.y0) });
    else setDrag({ ...d, rect: resizeRect(d.start, d.corner, x + d.ox, y + d.oy) });
  };

  const onUp = () => {
    const d = dragRef.current;
    if (!d) return;
    setDrag(null);
    if (d.kind === "draw") {
      const r = rectFromPoints(d.x0, d.y0, d.x1, d.y1);
      if (isBigEnough(r)) onCreate(d.tool, r);
    } else if (JSON.stringify(d.rect) !== JSON.stringify(d.start)) {
      onRect(d.key, d.rect);
    }
  };

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget || !selected || dragRef.current) return;
    if (e.key === "Delete" || e.key === "Backspace") {
      if (selected === "roi") return;
      e.preventDefault();
      onRemove(selected);
      return;
    }
    const step = e.shiftKey ? NUDGE_BIG : NUDGE;
    const d = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
    const s = find(selected);
    if (!d || !s) return;
    e.preventDefault();
    const next = moveRect(s.rect, d[0], d[1]);
    // Round away float noise so saved values stay tidy.
    const r = (n: number) => Math.round(n * 1e6) / 1e6;
    onRect(selected, { x: r(next.x), y: r(next.y), w: s.rect.w, h: s.rect.h });
  };

  const shown = (s: StageShape): RectNorm =>
    drag && (drag.kind === "move" || drag.kind === "resize") && drag.key === s.key ? drag.rect : s.rect;

  const weight = (s: StageShape) => (s.key === selected ? 2 : s.kind === "roi" ? 0 : 1);
  const ordered = [...shapes].sort((a, b) => weight(a) - weight(b));

  return (
    <div className={styles.fit}>
      <div
        ref={frame}
        className={styles.frame}
        style={{ "--ar": ratio } as CSSProperties}
        data-tool={tool}
        data-dragging={drag ? "true" : undefined}
        tabIndex={0}
        role="group"
        aria-label={label}
        onPointerDown={onDown}
        onPointerMove={onMove}
        onPointerUp={onUp}
        onPointerCancel={() => setDrag(null)}
        onKeyDown={onKey}
      >
        <img
          className={styles.img}
          src={src}
          alt={alt}
          draggable={false}
          onLoad={(e) => {
            const { naturalWidth: w, naturalHeight: h } = e.currentTarget;
            if (w > 0 && h > 0) setRatio(w / h);
          }}
        />
        {ordered.map((s) => {
          const r = shown(s);
          const isSel = s.key === selected;
          return (
            <div
              key={s.key}
              className={cx(styles.shape, styles[s.kind], isSel && styles.selected)}
              data-zone={s.key}
              style={{ left: pct(r.x), top: pct(r.y), width: pct(r.w), height: pct(r.h) }}
            >
              <span className={styles.tag}>{s.label}</span>
              {s.kind === "roi" && (
                <>
                  <span className={cx(styles.edge, styles.top)} data-zone={s.key} />
                  <span className={cx(styles.edge, styles.bottom)} data-zone={s.key} />
                  <span className={cx(styles.edge, styles.left)} data-zone={s.key} />
                  <span className={cx(styles.edge, styles.right)} data-zone={s.key} />
                </>
              )}
              {isSel && tool === "select" && CORNERS.map((c) => <span key={c} className={cx(styles.handle, styles[c])} data-handle={c} />)}
            </div>
          );
        })}
        {drag?.kind === "draw" && (
          <div
            className={cx(styles.shape, styles.preview, styles[drag.tool])}
            style={(() => {
              const r = rectFromPoints(drag.x0, drag.y0, drag.x1, drag.y1);
              return { left: pct(r.x), top: pct(r.y), width: pct(r.w), height: pct(r.h) };
            })()}
          />
        )}
      </div>
    </div>
  );
}
