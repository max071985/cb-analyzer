import { useRef, useState, type PointerEvent as RPointerEvent } from "react";
import { Button, Dialog } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { strings } from "./strings";
import styles from "./ManualAlign.module.css";

type Pt = [number, number];
type Which = "cap" | "ref";

export interface ManualAlignProps {
  captureUrl: string;
  referenceUrl: string;
  onApply: (capture: Pt[], reference: Pt[]) => void;
  onClose: () => void;
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

export function ManualAlign({ captureUrl, referenceUrl, onApply, onClose }: ManualAlignProps) {
  const s = useStrings(strings);
  const [pts, setPts] = useState<{ cap: Pt[]; ref: Pt[] }>({ cap: [], ref: [] });
  const [order, setOrder] = useState<Which[]>([]);

  const done = pts.cap.length === 4 && pts.ref.length === 4;
  // Alternate capture / reference, corner by corner. Either picture also accepts a click out of turn.
  const next: Which | null = done ? null : pts.cap.length > pts.ref.length && pts.ref.length < 4 ? "ref" : pts.cap.length < 4 ? "cap" : "ref";

  const add = (w: Which, p: Pt) => {
    if (pts[w].length >= 4) return;
    setPts((cur) => ({ ...cur, [w]: [...cur[w], p] }));
    setOrder((o) => [...o, w]);
  };
  const move = (w: Which, i: number, p: Pt) => setPts((cur) => ({ ...cur, [w]: cur[w].map((q, j) => (j === i ? p : q)) }));
  const undo = () => {
    const last = order[order.length - 1];
    if (!last) return;
    setPts((cur) => ({ ...cur, [last]: cur[last].slice(0, -1) }));
    setOrder((o) => o.slice(0, -1));
  };

  const step = done ? s.alignDone : next ? s.alignStep(pts[next].length + 1, next === "cap") : s.alignHint;

  return (
    <Dialog
      title={s.alignTitle}
      size="full"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" icon="undo" disabled={order.length === 0} onClick={undo}>
            {s.undo}
          </Button>
          <span className={styles.spacer} />
          <Button onClick={onClose}>{s.cancel}</Button>
          <Button variant="primary" disabled={!done} onClick={() => onApply(pts.cap, pts.ref)} data-testid="apply-manual">
            {s.apply}
          </Button>
        </>
      }
    >
      <div
        className={styles.wrap}
        onKeyDown={(e) => {
          if ((e.ctrlKey || e.metaKey) && e.code === "KeyZ") {
            e.preventDefault();
            undo();
          }
        }}
      >
        <p className={styles.step} data-testid="align-step" aria-live="polite">
          {step}
        </p>
        <div className={styles.panes}>
          <Pane title={s.paneCapture} count={s.pointsOf(pts.cap.length)} url={captureUrl} pts={pts.cap} active={next === "cap"} label={s.point} onAdd={(p) => add("cap", p)} onMove={(i, p) => move("cap", i, p)} testid="pane-cap" />
          <Pane title={s.paneReference} count={s.pointsOf(pts.ref.length)} url={referenceUrl} pts={pts.ref} active={next === "ref"} label={s.point} onAdd={(p) => add("ref", p)} onMove={(i, p) => move("ref", i, p)} testid="pane-ref" />
        </div>
      </div>
    </Dialog>
  );
}

interface PaneProps {
  title: string;
  count: string;
  url: string;
  pts: Pt[];
  active: boolean;
  label: (n: number) => string;
  onAdd: (p: Pt) => void;
  onMove: (i: number, p: Pt) => void;
  testid: string;
}

function Pane({ title, count, url, pts, active, label, onAdd, onMove, testid }: PaneProps) {
  const box = useRef<HTMLDivElement>(null);
  const drag = useRef<number | null>(null);

  const norm = (e: { clientX: number; clientY: number }): Pt => {
    const r = box.current!.getBoundingClientRect();
    return [clamp01((e.clientX - r.left) / r.width), clamp01((e.clientY - r.top) / r.height)];
  };

  return (
    <section className={styles.pane}>
      <header className={styles.paneHead}>
        <h3>{title}</h3>
        <span className={styles.count}>{count}</span>
      </header>
      <div className={styles.area}>
        <div
          ref={box}
          className={cx(styles.frame, active && styles.active, pts.length < 4 && styles.crosshair)}
          data-testid={testid}
          onClick={(e) => {
            if ((e.target as HTMLElement).closest("[data-pt]")) return;
            onAdd(norm(e));
          }}
        >
          <img src={url} alt="" draggable={false} className={styles.img} />
          {pts.map((p, i) => (
            <button
              key={i}
              type="button"
              data-pt={i + 1}
              aria-label={label(i + 1)}
              className={styles.pt}
              style={{ left: `${p[0] * 100}%`, top: `${p[1] * 100}%` }}
              onPointerDown={(e: RPointerEvent<HTMLButtonElement>) => {
                e.stopPropagation();
                drag.current = i;
                e.currentTarget.setPointerCapture(e.pointerId);
              }}
              onPointerMove={(e) => {
                if (drag.current === i) onMove(i, norm(e));
              }}
              onPointerUp={(e) => {
                drag.current = null;
                if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
              }}
              onKeyDown={(e) => {
                const d = e.shiftKey ? 0.02 : 0.005;
                const dx = e.key === "ArrowLeft" ? -d : e.key === "ArrowRight" ? d : 0;
                const dy = e.key === "ArrowUp" ? -d : e.key === "ArrowDown" ? d : 0;
                if (dx || dy) {
                  e.preventDefault();
                  onMove(i, [clamp01(p[0] + dx), clamp01(p[1] + dy)]);
                }
              }}
            >
              {i + 1}
            </button>
          ))}
        </div>
      </div>
    </section>
  );
}
