import { useState, type KeyboardEvent } from "react";
import { useFieldProps } from "../../ui/Field";
import styles from "../../ui/Field.module.css";
import { cx } from "../../ui/cx";
import { parseLimit, settleLimit, type Limit } from "./limits";

const PARTIAL = /^[-+]?\d*[.,]?\d*$/;
const fmt = (n: number | null) => (n === null ? "" : String(Number(n.toFixed(6))));

interface Props {
  value: number | null;
  limit: Limit;
  step: number;
  suffix?: string;
  /** Allows an empty field; also where the arrows start from then. */
  emptyStart?: number;
  onChange(n: number | null): void;
}

/**
 * Like `NumberInput`, but what is typed stays as typed while the field has focus, so a cold limit
 * can be entered without its minus and an optional value can be cleared. A stored value outside
 * the limits is shown as it is until the user edits it.
 */
export function LimitInput({ value, limit, step, suffix, emptyStart, onChange }: Props) {
  const f = useFieldProps();
  const [draft, setDraft] = useState<string | null>(null);

  const change = (raw: string) => {
    if (!PARTIAL.test(raw)) return;
    setDraft(raw);
    if (emptyStart !== undefined && raw === "") return onChange(null);
    const n = parseLimit(raw, limit);
    if (n !== null) onChange(n);
  };

  const blur = () => {
    if (draft === null) return;
    const n = settleLimit(draft, limit);
    if (n !== null) onChange(n);
    setDraft(null);
  };

  const key = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    const base = value ?? emptyStart ?? limit.min;
    const next = Number((base + (e.key === "ArrowUp" ? step : -step)).toFixed(6));
    setDraft(null);
    onChange(Math.min(limit.max, Math.max(limit.min, next)));
  };

  return (
    <span className={styles.numberWrap}>
      <input
        type="text"
        inputMode="decimal"
        autoComplete="off"
        className={cx(styles.control, styles.number, suffix && styles.hasSuffix)}
        value={draft ?? fmt(value)}
        onChange={(e) => change(e.target.value)}
        onBlur={blur}
        onKeyDown={key}
        {...f}
      />
      {suffix && <span className={styles.suffix}>{suffix}</span>}
    </span>
  );
}
