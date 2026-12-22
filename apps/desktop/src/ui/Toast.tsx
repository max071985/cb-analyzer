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
import { createPortal } from "react-dom";
import { IconButton } from "./Button";
import { Icon } from "./Icon";
import styles from "./Toast.module.css";
import { cx } from "./cx";
import { TOP_LAYER_EVENT } from "./Dialog";
import { dialogStack, noteToastPress } from "./topLayer";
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
  const next = useRef(1);
  // Where keyboard focus was before it moved into a toast.
  const returnTo = useRef<HTMLElement | null>(null);
  // One node for the app's lifetime: it is moved between parents, so toasts are never remounted
  // and keep their timers. popover="manual" puts it in the top layer.
  const [host] = useState(() => {
    const el = document.createElement("div");
    el.popover = "manual";
    el.className = styles.host;
    return el;
  });

  const dismiss = useCallback((id: number) => setItems((l) => l.filter((t) => t.id !== id)), []);
  const show = useCallback((t: ToastInput) => {
    const id = next.current++;
    setItems((l) => [...l, { ...t, id }].slice(-MAX));
    return id;
  }, []);

  // Everything outside a modal dialog is inert, so the toasts live inside the topmost one.
  const place = useCallback(() => {
    const parent = dialogStack.top() ?? document.body;
    if (host.parentNode !== parent) parent.appendChild(host);
    try {
      // Re-showing also puts it above a dialog that has just (re)opened.
      if (host.matches(":popover-open")) host.hidePopover();
      host.showPopover();
    } catch {
      // not supported: stays in normal flow
    }
  }, [host]);

  useLayoutEffect(() => {
    place();
    window.addEventListener(TOP_LAYER_EVENT, place);
    return () => {
      window.removeEventListener(TOP_LAYER_EVENT, place);
      host.remove();
    };
  }, [host, place]);

  // A focused toast that disappears would drop focus on <body>, outside an open dialog.
  useLayoutEffect(() => {
    const back = returnTo.current;
    if (back?.isConnected && document.activeElement === document.body) {
      // Once only: a later toast must not pull focus back here.
      returnTo.current = null;
      back.focus();
    }
  }, [items]);

  const api = useMemo(() => ({ show, dismiss }), [show, dismiss]);
  const polite = items.filter((t) => t.tone !== "error");
  const errors = items.filter((t) => t.tone === "error");

  return (
    <ToastContext.Provider value={api}>
      {children}
      {createPortal(
        <div
          className={styles.inner}
          onPointerDown={() => noteToastPress()}
          // A mouse click must not pull focus out of the dialog.
          onMouseDown={(e) => e.preventDefault()}
          onFocus={(e) => {
            const from = e.relatedTarget;
            if (from instanceof HTMLElement && !host.contains(from)) returnTo.current = from;
          }}
          onBlur={(e) => {
            if (e.relatedTarget && !host.contains(e.relatedTarget)) returnTo.current = null;
          }}
        >
          <div className={styles.list} aria-live="polite" role="status">
            {polite.map((t) => <ToastView key={t.id} item={t} onDone={dismiss} />)}
          </div>
          <div className={styles.list} aria-live="assertive" role="alert">
            {errors.map((t) => <ToastView key={t.id} item={t} onDone={dismiss} />)}
          </div>
        </div>,
        host,
      )}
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
      // The dialog's own Escape handler does not see keys from here: close the toast only.
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.preventDefault();
        e.stopPropagation();
        onDone(item.id);
      }}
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
