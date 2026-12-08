import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import styles from "./Popover.module.css";
import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";

const CloseContext = createContext<(() => void) | null>(null);

export interface PopoverTriggerProps {
  onClick: () => void;
  "aria-expanded": boolean;
  ref: (el: HTMLElement | null) => void;
}

export interface PopoverProps {
  trigger: (p: PopoverTriggerProps) => ReactNode;
  children: ReactNode | ((close: () => void) => ReactNode);
  align?: "start" | "end";
}

const GAP = 6;
const MARGIN = 8;

export function Popover({ trigger, children, align = "start" }: PopoverProps) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null);
  const anchor = useRef<HTMLElement | null>(null);
  const panel = useRef<HTMLDivElement>(null);

  const close = useCallback((restoreFocus = true) => {
    setOpen(false);
    setPos(null);
    if (restoreFocus) anchor.current?.focus();
  }, []);

  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const a = anchor.current?.getBoundingClientRect();
      const p = panel.current;
      if (!a || !p) return;
      const w = p.offsetWidth;
      const h = p.offsetHeight;
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      let left = align === "end" ? a.right - w : a.left;
      left = Math.max(MARGIN, Math.min(left, vw - w - MARGIN));
      const below = vh - a.bottom - GAP - MARGIN;
      const above = a.top - GAP - MARGIN;
      const flip = h > below && above > below;
      const room = flip ? above : below;
      const top = flip ? Math.max(MARGIN, a.top - GAP - Math.min(h, room)) : a.bottom + GAP;
      setPos({ left, top, maxHeight: room });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [open, align]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      const t = e.target as Node;
      if (panel.current?.contains(t) || anchor.current?.contains(t)) return;
      close(false);
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // Keep a surrounding dialog open: only the popover closes.
      e.preventDefault();
      e.stopPropagation();
      close();
    };
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [open, close]);

  return (
    <>
      {trigger({
        onClick: () => (open ? close() : setOpen(true)),
        "aria-expanded": open,
        ref: (el) => {
          anchor.current = el;
        },
      })}
      {open && (
        <CloseContext.Provider value={close}>
          <div
            ref={panel}
            className={cx(styles.panel, !pos && styles.measuring)}
            style={pos ? { left: pos.left, top: pos.top, maxHeight: pos.maxHeight } : undefined}
          >
            {typeof children === "function" ? children(close) : children}
          </div>
        </CloseContext.Provider>
      )}
    </>
  );
}

export function Menu({ children, label }: { children: ReactNode; label?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useContext(CloseContext);
  const items = () => Array.from(ref.current?.querySelectorAll<HTMLElement>("[role=menuitem]:not(:disabled)") ?? []);

  useEffect(() => {
    items()[0]?.focus();
  }, []);

  const onKey = (e: KeyboardEvent) => {
    const list = items();
    const i = list.indexOf(document.activeElement as HTMLElement);
    let next = -1;
    if (e.key === "ArrowDown") next = (i + 1) % list.length;
    else if (e.key === "ArrowUp") next = (i - 1 + list.length) % list.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = list.length - 1;
    else if (e.key === "Tab") close?.();
    if (next >= 0) {
      e.preventDefault();
      list[next]?.focus();
    }
  };

  return (
    <div ref={ref} role="menu" aria-label={label} className={styles.menu} onKeyDown={onKey}>
      {children}
    </div>
  );
}

export interface MenuItemProps {
  icon?: IconName;
  danger?: boolean;
  onSelect: () => void;
  shortcut?: string;
  disabled?: boolean;
  children: ReactNode;
}

/** Closes the surrounding Popover after selecting. */
export function MenuItem({ icon, danger, onSelect, shortcut, disabled, children }: MenuItemProps) {
  const close = useContext(CloseContext);
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      className={cx(styles.item, danger && styles.danger)}
      onClick={() => {
        close?.();
        onSelect();
      }}
    >
      <span className={styles.icon}>{icon && <Icon name={icon} size={16} />}</span>
      <span className={styles.text}>{children}</span>
      {shortcut && <span className={styles.shortcut}>{shortcut}</span>}
    </button>
  );
}
