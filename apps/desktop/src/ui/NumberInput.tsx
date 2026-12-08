import { useEffect, useRef, useState, type ComponentProps, type FocusEvent, type KeyboardEvent } from "react";
import { useFieldProps } from "./Field";
import styles from "./Field.module.css";
import { cx } from "./cx";

export interface NumberInputProps
  extends Omit<ComponentProps<"input">, "value" | "onChange" | "min" | "max" | "step" | "type" | "size"> {
  value: number;
  onChange: (n: number) => void;
  min?: number;
  max?: number;
  step?: number;
  suffix?: string;
}

const PARTIAL = /^[-+]?\d*[.,]?\d*$/;

function fmt(n: number): string {
  return Number.isFinite(n) ? String(Number(n.toFixed(6))) : "";
}

function parse(raw: string): number | null {
  if (!/\d/.test(raw)) return null;
  const n = Number(raw.replace(",", "."));
  return Number.isFinite(n) ? n : null;
}

/** Keeps a draft string so "-", "" and "0." can be typed; only valid numbers reach `onChange`. */
export function NumberInput({ value, onChange, min, max, step = 1, suffix, className, onBlur, onKeyDown, ...rest }: NumberInputProps) {
  const f = useFieldProps(rest);
  const [draft, setDraft] = useState(fmt(value));
  const last = useRef(value);

  // Follow outside changes, but never overwrite what the user is mid-typing.
  useEffect(() => {
    if (value !== last.current) {
      last.current = value;
      if (parse(draft) !== value) setDraft(fmt(value));
    }
  }, [value, draft]);

  const clamp = (n: number) => Math.min(max ?? Infinity, Math.max(min ?? -Infinity, n));
  const commit = (n: number) => {
    last.current = n;
    onChange(n);
  };

  const change = (raw: string) => {
    if (!PARTIAL.test(raw)) return;
    setDraft(raw);
    const n = parse(raw);
    if (n !== null && n === clamp(n)) commit(n);
  };

  const blur = (e: FocusEvent<HTMLInputElement>) => {
    const n = parse(draft);
    if (n === null) setDraft(fmt(value));
    else {
      const c = clamp(n);
      if (c !== value) commit(c);
      setDraft(fmt(c));
    }
    onBlur?.(e);
  };

  const key = (e: KeyboardEvent<HTMLInputElement>) => {
    onKeyDown?.(e);
    if (e.defaultPrevented || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    e.preventDefault();
    const base = parse(draft) ?? value;
    const c = clamp(Number((base + (e.key === "ArrowUp" ? step : -step)).toFixed(6)));
    setDraft(fmt(c));
    commit(c);
  };

  return (
    <span className={cx(styles.numberWrap, className)}>
      <input
        type="text"
        inputMode="decimal"
        autoComplete="off"
        className={cx(styles.control, styles.number, suffix && styles.hasSuffix)}
        value={draft}
        onChange={(e) => change(e.target.value)}
        onBlur={blur}
        onKeyDown={key}
        {...rest}
        {...f}
      />
      {suffix && <span className={styles.suffix}>{suffix}</span>}
    </span>
  );
}
