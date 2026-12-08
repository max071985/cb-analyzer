import type { CSSProperties } from "react";
import { createContext, useContext, useId, type ComponentProps, type ReactNode } from "react";
import styles from "./Field.module.css";
import { cx } from "./cx";
import { Icon } from "./Icon";

interface FieldCtx {
  id: string;
  describedBy?: string;
  invalid: boolean;
}
const FieldContext = createContext<FieldCtx | null>(null);

/** Id and aria wiring for a control placed inside a Field. */
export function useFieldProps(own: { id?: string; "aria-describedby"?: string } = {}) {
  const f = useContext(FieldContext);
  return {
    id: own.id ?? f?.id,
    "aria-describedby": own["aria-describedby"] ?? f?.describedBy,
    "aria-invalid": f?.invalid || undefined,
  };
}

export interface FieldProps {
  label: string;
  hint?: ReactNode;
  error?: ReactNode;
  children: ReactNode;
}

export function Field({ label, hint, error, children }: FieldProps) {
  const id = useId();
  const noteId = `${id}-note`;
  const note = error || hint;
  return (
    <FieldContext.Provider value={{ id, describedBy: note ? noteId : undefined, invalid: !!error }}>
      <div className={styles.field}>
        <label htmlFor={id} className={styles.label}>{label}</label>
        {children}
        {note && <p id={noteId} className={cx(styles.note, !!error && styles.error)}>{note}</p>}
      </div>
    </FieldContext.Provider>
  );
}

export function TextInput({ className, ...rest }: ComponentProps<"input">) {
  const f = useFieldProps(rest);
  return <input type="text" className={cx(styles.control, className)} {...rest} {...f} />;
}

export function Select({ className, children, ...rest }: ComponentProps<"select">) {
  const f = useFieldProps(rest);
  return (
    <span className={cx(styles.selectWrap, className)}>
      <select className={cx(styles.control, styles.select)} {...rest} {...f}>
        {children}
      </select>
      <Icon name="chevron-down" size={16} className={styles.chevron} />
    </span>
  );
}

export interface SliderProps
  extends Omit<ComponentProps<"input">, "value" | "onChange" | "min" | "max" | "step" | "type" | "size"> {
  value: number;
  onChange: (n: number) => void;
  min: number;
  max: number;
  step?: number;
}

export function Slider({ value, onChange, className, ...rest }: SliderProps) {
  const f = useFieldProps(rest);
  const pct = ((value - rest.min) / (rest.max - rest.min || 1)) * 100;
  return (
    <input
      type="range"
      className={cx(styles.slider, className)}
      style={{ "--pct": `${Math.min(100, Math.max(0, pct))}%` } as CSSProperties}
      value={value}
      onChange={(e) => onChange(Number(e.target.value))}
      {...rest}
      {...f}
    />
  );
}

export interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label?: ReactNode;
  disabled?: boolean;
  id?: string;
  "aria-label"?: string;
}

export function Switch({ checked, onChange, label, disabled, ...rest }: SwitchProps) {
  const auto = useId();
  const f = useFieldProps(rest);
  const id = f.id ?? auto;
  return (
    <span className={styles.switchRow}>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        className={cx(styles.switch, checked && styles.on)}
        onClick={() => onChange(!checked)}
        {...rest}
        {...f}
        id={id}
      >
        <span className={styles.knob} />
      </button>
      {label && (
        <label htmlFor={id} className={styles.switchLabel}>{label}</label>
      )}
    </span>
  );
}

export function Spinner({ size = 18, className, label }: { size?: number; className?: string; label?: string }) {
  return (
    <svg
      className={cx(styles.spinner, className)}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      role={label ? "progressbar" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      <circle cx="12" cy="12" r="9" stroke="currentColor" strokeOpacity=".2" strokeWidth="2.5" />
      <path d="M21 12a9 9 0 0 0-9-9" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" />
    </svg>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className={styles.kbd}>{children}</kbd>;
}
