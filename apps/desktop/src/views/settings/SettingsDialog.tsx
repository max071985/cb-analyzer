import { useId, useRef, useState, type KeyboardEvent } from "react";
import { api } from "../../api";
import { useI18n, type Locale } from "../../i18n";
import { contrastHex } from "../../theme/color";
import { builtinById } from "../../theme/builtin";
import type { ThemeDef } from "../../theme/types";
import { useTheme } from "../../theme/ThemeProvider";
import { useStrings } from "../../useStrings";
import { Button, ConfirmDialog, Dialog, Icon, IconButton, Segmented, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { resolveColors } from "./resolve";
import styles from "./SettingsDialog.module.css";
import { strings } from "./strings";
import { ThemeThumb } from "./ThemeThumb";

export interface SettingsDialogProps {
  onClose(): void;
}

const LOW_CONTRAST = 4.5;

const LANGUAGES = [
  { value: "en" as const, label: "English" },
  { value: "ru" as const, label: "Русский" },
];

function messageOf(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/** The active theme as a new file of the user's own: reserved ids would be refused on install. */
function copyOf(active: ThemeDef, suffix: string): ThemeDef {
  const id = (active.id.startsWith("my-") ? active.id : `my-${active.id}`).slice(0, 40).replace(/-+$/, "");
  return {
    schema: 1,
    id,
    name: `${active.name} (${suffix})`.slice(0, 40),
    version: "1.0.0",
    appearance: active.appearance,
    colors: resolveColors(active),
    radius: active.radius ?? 8,
  };
}

/** Rendered only while open. */
export function SettingsDialog({ onClose }: SettingsDialogProps) {
  const s = useStrings(strings);
  const { locale, setLocale } = useI18n();
  const theme = useTheme();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState<ThemeDef | null>(null);
  const group = useRef<HTMLDivElement>(null);
  const headingId = useId();

  const items: { id: string }[] = [
    { id: "system" },
    ...theme.builtin.map((t) => ({ id: t.id })),
    ...theme.installed.map((t) => ({ id: t.id })),
  ];

  const onKey = (e: KeyboardEvent) => {
    if (!(e.target instanceof HTMLElement) || e.target.getAttribute("role") !== "radio") return;
    const at = Math.max(0, items.findIndex((i) => i.id === theme.choice));
    let to = at;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") to = (at + 1) % items.length;
    else if (e.key === "ArrowLeft" || e.key === "ArrowUp") to = (at - 1 + items.length) % items.length;
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = items.length - 1;
    else return;
    e.preventDefault();
    theme.setChoice(items[to].id);
    requestAnimationFrame(() => group.current?.querySelectorAll<HTMLElement>("[role=radio]")[to]?.focus());
  };

  const install = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const path = await api.pickThemeFile(s.installTitle);
      if (!path) return;
      const def = await theme.install(path);
      toast.show({ tone: "ok", message: s.installed(def.name) });
    } catch (e) {
      toast.show({ tone: "error", message: `${s.installFailed} ${messageOf(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const saveCopy = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const copy = copyOf(theme.active, s.copySuffix);
      const path = await api.pickSaveTheme(copy.id, s.saveCopyTitle);
      if (!path) return;
      const out = await api.exportTheme(copy, path);
      toast.show({ tone: "ok", message: s.saved(baseName(out || path)) });
    } catch (e) {
      toast.show({ tone: "error", message: `${s.saveFailed} ${messageOf(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const confirmRemove = async () => {
    const def = removing;
    setRemoving(null);
    if (!def) return;
    try {
      await theme.remove(def.id);
      toast.show({ message: s.removed(def.name) });
    } catch (e) {
      toast.show({ tone: "error", message: `${s.removeFailed} ${messageOf(e)}` });
    }
  };

  const openManual = async () => {
    try {
      await api.openManual(locale);
    } catch (e) {
      toast.show({ tone: "error", message: `${s.manualFailed} ${messageOf(e)}` });
    }
  };

  const bench = builtinById("bench")!;
  const graphite = builtinById("graphite")!;

  return (
    <>
      <Dialog title={s.title} onClose={onClose}>
        <div className={styles.sections}>
          <section className={styles.section} aria-labelledby={headingId}>
            <h3 id={headingId} className={styles.heading}>{s.theme}</h3>
            <div ref={group} role="radiogroup" aria-labelledby={headingId} className={styles.grid} onKeyDown={onKey}>
              <ThemeOption
                selected={theme.choice === "system"}
                name={s.system}
                onPick={() => theme.setChoice("system")}
                preview={
                  <span className={styles.split}>
                    <ThemeThumb def={bench} />
                    <span className={styles.half}><ThemeThumb def={graphite} /></span>
                  </span>
                }
              />
              {[...theme.builtin, ...theme.installed].map((def) => {
                const isInstalled = theme.installed.includes(def);
                const low = contrastHex(def.colors.text, def.colors.background) < LOW_CONTRAST;
                return (
                  <ThemeOption
                    key={def.id}
                    selected={theme.choice === def.id}
                    name={def.name}
                    note={isInstalled && def.author ? s.byAuthor(def.author) : undefined}
                    warn={low ? s.lowContrast : undefined}
                    warnTip={s.lowContrastTip}
                    onPick={() => theme.setChoice(def.id)}
                    onRemove={isInstalled ? () => setRemoving(def) : undefined}
                    removeLabel={s.remove(def.name)}
                    preview={<ThemeThumb def={def} />}
                  />
                );
              })}
            </div>

            <div className={styles.actions}>
              <Button onClick={install} disabled={busy}>{s.install}</Button>
              <Button variant="ghost" onClick={saveCopy} disabled={busy}>{s.saveCopy}</Button>
            </div>
            <p className={styles.hint}>{s.dropHint}</p>

            {theme.skipped.length > 0 && (
              <details className={styles.skipped}>
                <summary>
                  <Icon name="chevron-down" size={14} className={styles.caret} />
                  {s.skipped(theme.skipped.length)}
                </summary>
                <ul>
                  {theme.skipped.map((k) => (
                    <li key={k.file}>
                      <span className={styles.file}>{k.file}</span>
                      <span className={styles.reason}>{k.reason}</span>
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </section>

          <section className={cx(styles.section, styles.language)}>
            <h3 className={styles.heading}>{s.language}</h3>
            <Segmented<Locale>
              label={s.language}
              options={LANGUAGES}
              value={locale}
              onChange={setLocale}
            />
          </section>

          <section className={cx(styles.section, styles.language)}>
            <h3 className={styles.heading}>{s.help}</h3>
            <Button onClick={openManual}>{s.openManual}</Button>
          </section>
        </div>
      </Dialog>

      {removing && (
        <ConfirmDialog
          title={s.removeTitle(removing.name)}
          body={s.removeBody}
          confirmLabel={s.removeConfirm}
          danger
          onConfirm={confirmRemove}
          onCancel={() => setRemoving(null)}
        />
      )}
    </>
  );
}

interface OptionProps {
  selected: boolean;
  name: string;
  note?: string;
  warn?: string;
  warnTip?: string;
  preview: React.ReactNode;
  onPick: () => void;
  onRemove?: () => void;
  removeLabel?: string;
}

function ThemeOption({ selected, name, note, warn, warnTip, preview, onPick, onRemove, removeLabel }: OptionProps) {
  const noteId = useId();
  const hasNote = !!(note || warn);
  return (
    <div className={styles.item}>
      <button
        type="button"
        role="radio"
        aria-checked={selected}
        aria-label={name}
        aria-describedby={hasNote ? noteId : undefined}
        tabIndex={selected ? 0 : -1}
        data-autofocus={selected ? "" : undefined}
        className={styles.radio}
        onClick={onPick}
      >
        <span className={styles.preview}>{preview}</span>
        <span className={styles.caption}>
          <span className={styles.name}>
            {name}
            {selected && <Icon name="check" size={15} className={styles.check} />}
          </span>
          {hasNote && (
            <span id={noteId} className={styles.note}>
              {note}
              {note && warn && " · "}
              {warn && <span title={warnTip}>{warn}</span>}
            </span>
          )}
        </span>
      </button>
      {onRemove && (
        <IconButton icon="trash" label={removeLabel ?? ""} size="sm" className={styles.remove} onClick={onRemove} />
      )}
    </div>
  );
}
