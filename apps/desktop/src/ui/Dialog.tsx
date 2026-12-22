import { useEffect, useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { Button, IconButton } from "./Button";
import styles from "./Dialog.module.css";
import { cx } from "./cx";
import { dialogStack, isToastEcho } from "./topLayer";
import { useStrings, defineStrings } from "../useStrings";

/** Fired when the topmost modal dialog changes, so the toast host can move into the new one. */
export const TOP_LAYER_EVENT = "cb-ui-top-layer";

const strings = defineStrings({
  en: { close: "Close", cancel: "Cancel" },
  ru: { close: "Закрыть", cancel: "Отмена" },
});

export interface DialogProps {
  title: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  size?: "sm" | "md" | "lg" | "full";
  /** false: Escape, backdrop and the close button do nothing (the caller decides). */
  dismissable?: boolean;
}

const FOCUSABLE = "button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])";

function announceTop(d: HTMLDialogElement) {
  dialogStack.push(d);
  window.dispatchEvent(new Event(TOP_LAYER_EVENT));
}

export function Dialog({ title, onClose, children, footer, size = "md", dismissable = true }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const downOnBackdrop = useRef(false);
  const s = useStrings(strings);

  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (!d.open) d.showModal();
    const first =
      d.querySelector<HTMLElement>("[data-autofocus]") ??
      d.querySelector<HTMLElement>(`[data-dialog-body] ${FOCUSABLE}, [data-dialog-footer] ${FOCUSABLE}`);
    first?.focus();
    announceTop(d);
    return () => {
      if (d.open) d.close();
    };
  }, []);

  // Layout cleanup runs while the dialog is still in the document, so the toasts can leave first.
  useLayoutEffect(() => {
    const d = ref.current;
    return () => {
      if (!d) return;
      dialogStack.remove(d);
      window.dispatchEvent(new Event(TOP_LAYER_EVENT));
    };
  }, []);

  return (
    <dialog
      ref={ref}
      className={cx(styles.dialog, styles[size])}
      aria-labelledby={titleId}
      // React decides when it closes. Handled on keydown because Chromium force-closes a dialog
      // whose `cancel` was already prevented once; onClose is the last resort for that.
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.defaultPrevented) return;
        e.preventDefault();
        e.stopPropagation();
        if (dismissable) onClose();
      }}
      onCancel={(e) => e.preventDefault()}
      onClose={(e) => {
        const d = ref.current;
        if (e.target === d && d.isConnected && !d.open) {
          d.showModal();
          announceTop(d);
        }
      }}
      onPointerDown={(e) => {
        downOnBackdrop.current = e.target === ref.current && !isToastEcho();
      }}
      onClick={(e) => {
        if (e.target === ref.current && downOnBackdrop.current && dismissable) onClose();
        downOnBackdrop.current = false;
      }}
    >
      <div className={styles.frame}>
        <header className={styles.header}>
          <h2 id={titleId} className={styles.title}>{title}</h2>
          {dismissable && <IconButton icon="close" label={s.close} size="sm" onClick={onClose} />}
        </header>
        <div className={styles.body} data-dialog-body>{children}</div>
        {footer && <footer className={styles.footer} data-dialog-footer>{footer}</footer>}
      </div>
    </dialog>
  );
}

export interface ConfirmDialogProps {
  title: string;
  body: ReactNode;
  confirmLabel: string;
  cancelLabel?: string;
  danger?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({ title, body, confirmLabel, cancelLabel, danger, onConfirm, onCancel }: ConfirmDialogProps) {
  const s = useStrings(strings);
  return (
    <Dialog
      title={title}
      size="sm"
      onClose={onCancel}
      footer={
        <>
          <Button data-autofocus onClick={onCancel}>{cancelLabel ?? s.cancel}</Button>
          <Button variant={danger ? "danger" : "primary"} onClick={onConfirm}>{confirmLabel}</Button>
        </>
      }
    >
      <p className={styles.confirmBody}>{body}</p>
    </Dialog>
  );
}
