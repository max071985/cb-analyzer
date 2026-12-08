import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import styles from "./Segmented.module.css";
import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
  title?: string;
}

export interface SegmentedProps<T extends string> {
  label: string;
  options: SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
  size?: "md" | "sm";
}

export function Segmented<T extends string>({ label, options, value, onChange, size = "md" }: SegmentedProps<T>) {
  const root = useRef<HTMLDivElement>(null);
  const [pill, setPill] = useState<{ x: number; w: number } | null>(null);
  const [ready, setReady] = useState(false);
  const index = Math.max(0, options.findIndex((o) => o.value === value));

  useLayoutEffect(() => {
    const measure = () => {
      const el = root.current?.querySelectorAll<HTMLElement>("[role=radio]")[index];
      if (el) setPill({ x: el.offsetLeft, w: el.offsetWidth });
    };
    measure();
    const ro = new ResizeObserver(measure);
    if (root.current) ro.observe(root.current);
    return () => ro.disconnect();
  }, [index, options.length, size, options.map((o) => o.label).join("|")]);

  // Skip the slide on first paint
  useLayoutEffect(() => {
    const id = requestAnimationFrame(() => setReady(true));
    return () => cancelAnimationFrame(id);
  }, []);

  const onKey = (e: KeyboardEvent) => {
    const dir = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!dir) return;
    e.preventDefault();
    const next = options[(index + dir + options.length) % options.length];
    onChange(next.value);
    requestAnimationFrame(() => root.current?.querySelectorAll<HTMLElement>("[role=radio]")[options.indexOf(next)]?.focus());
  };

  return (
    <div ref={root} role="radiogroup" aria-label={label} className={cx(styles.root, size === "sm" && styles.sm)} onKeyDown={onKey}>
      {pill && (
        <span
          className={cx(styles.pill, ready && styles.animate)}
          style={{ width: pill.w, transform: `translateX(${pill.x}px)` }}
          aria-hidden="true"
        />
      )}
      {options.map((o) => {
        const selected = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            title={o.title}
            className={cx(styles.opt, selected && styles.selected)}
            onClick={() => onChange(o.value)}
          >
            {o.icon && <Icon name={o.icon} size={size === "sm" ? 15 : 16} />}
            {o.label}
          </button>
        );
      })}
    </div>
  );
}
