import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { IconButton } from "./Button";
import { Icon } from "./Icon";
import styles from "./Toast.module.css";
import { cx } from "./cx";
import { TOP_LAYER_EVENT } from "./Dialog";
import { defineStrings, useStrings } from "../useStrings";

const strings = defineStrings({
  en: { dismiss: "Dismiss" },
  ru: { dismiss: "Закрыть" },
});

export interface ToastInput {
  message: string;
  tone?: "info" | "ok" | "error";
  action?: { label: string; onClick: () => void };
}

interface ToastItem extends ToastInput {
  id: number;
}

interface ToastApi {
  show: (t: ToastInput) => number;
  dismiss: (id: number) => void;
}

const ToastContext = createContext<ToastApi | null>(null);

const MAX = 3;
const LIFE = 5000;
const LIFE_ERROR = 10000;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);
  const host = useRef<HTMLDivElement>(null);
  const next = useRef(1);

  const dismiss = useCallback((id: number) => setItems((l) => l.filter((t) => t.id !== id)), []);
  const show = useCallback((t: ToastInput) => {
    const id = next.current++;
    setItems((l) => [...l, { ...t, id }].slice(-MAX));
    return id;
  }, []);

  // A popover="manual" host lives in the top layer, so it can sit above a modal <dialog>.
  // Re-showing moves it to the top of the stack.
  const raise = useCallback(() => {
    const el = host.current;
    if (!el?.showPopover) return;
    try {
      if (el.matches(":popover-open")) el.hidePopover();
      el.showPopover();
    } catch {
      // not supported: stays in normal flow
    }
  }, []);

  useLayoutEffect(() => {
    raise();
  }, [items.length, raise]);

  useEffect(() => {
    window.addEventListener(TOP_LAYER_EVENT, raise);
    return () => window.removeEventListener(TOP_LAYER_EVENT, raise);
  }, [raise]);

  const api = useMemo(() => ({ show, dismiss }), [show, dismiss]);
  const polite = items.filter((t) => t.tone !== "error");
  const errors = items.filter((t) => t.tone === "error");

  return (
    <ToastContext.Provider value={api}>
      {children}
      <div ref={host} popover="manual" className={styles.host}>
        <div className={styles.list} aria-live="polite" role="status">
          {polite.map((t) => <ToastView key={t.id} item={t} onDone={dismiss} />)}
        </div>
        <div className={styles.list} aria-live="assertive" role="alert">
          {errors.map((t) => <ToastView key={t.id} item={t} onDone={dismiss} />)}
        </div>
      </div>
    </ToastContext.Provider>
  );
}

function ToastView({ item, onDone }: { item: ToastItem; onDone: (id: number) => void }) {
  const s = useStrings(strings);
  const [paused, setPaused] = useState(false);
  const left = useRef(item.tone === "error" ? LIFE_ERROR : LIFE);

  useEffect(() => {
    if (paused) return;
    const start = performance.now();
    const timer = setTimeout(() => onDone(item.id), left.current);
    return () => {
      clearTimeout(timer);
      left.current -= performance.now() - start;
    };
  }, [paused, item.id, onDone]);

  const tone = item.tone ?? "info";
  return (
    <div
      className={cx(styles.toast, styles[tone])}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={() => setPaused(false)}
    >
      {tone !== "info" && <Icon name={tone === "ok" ? "check" : "warning"} size={16} className={styles.mark} />}
      <div className={styles.content}>
        <span className={styles.msg}>{item.message}</span>
        {item.action && (
          <button
            type="button"
            className={styles.action}
            onClick={() => {
              item.action!.onClick();
              onDone(item.id);
            }}
          >
            {item.action.label}
          </button>
        )}
      </div>
      <IconButton icon="close" label={s.dismiss} size="sm" onClick={() => onDone(item.id)} />
    </div>
  );
}

export function useToast(): ToastApi {
  const v = useContext(ToastContext);
  if (!v) throw new Error("useToast outside ToastProvider");
  return v;
}
