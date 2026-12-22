import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { api } from "../../api";
import { useI18n, type Locale } from "../../i18n";
import { contrastFixes } from "../../theme/contrast";
import { builtinById } from "../../theme/builtin";
import type { ThemeDef } from "../../theme/types";
import { updates, useUpdates } from "../../state/UpdateChip";
import type { ReleaseEntry } from "../../types";
import { useTheme } from "../../theme/ThemeProvider";
import { useStrings } from "../../useStrings";
import { Button, ConfirmDialog, Dialog, Icon, IconButton, Segmented, Spinner, Switch, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { resolveColors } from "./resolve";
import styles from "./SettingsDialog.module.css";
import { strings } from "./strings";
import { ThemeThumb } from "./ThemeThumb";
import { UpdateDialog } from "./UpdateDialog";
import { isAheadOfRelease } from "./version";

export interface SettingsDialogProps {
  /** Open at the update that was found. */
  showUpdates?: boolean;
  onClose(): void;
}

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

function formatDate(iso: string | null | undefined, locale: Locale): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleDateString(locale, { year: "numeric", month: "short", day: "numeric" });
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
export function SettingsDialog({ showUpdates = false, onClose }: SettingsDialogProps) {
  const s = useStrings(strings);
  const { locale, setLocale } = useI18n();
  const theme = useTheme();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState<ThemeDef | null>(null);
  const [appVer, setAppVer] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const { result: found, checkOnLaunch } = useUpdates();
  /** A check at launch is shown only if it found something; "up to date" answers a click. */
  const [asked, setAsked] = useState(false);
  const updateResult = asked || found?.status === "update_available" ? found : null;
  const [older, setOlder] = useState<ReleaseEntry[] | "loading" | { error: string } | null>(null);
  const updatesSection = useRef<HTMLElement>(null);
  /** The version being installed, and the older one waiting for a yes. */
  const [installing, setInstalling] = useState<string | null>(null);
  const [goingBack, setGoingBack] = useState<string | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const group = useRef<HTMLDivElement>(null);
  const headingId = useId();

  useEffect(() => {
    let alive = true;
    api
      .appVersion()
      .then((v) => {
        if (alive) setAppVer(v);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (!showUpdates) return;
    updatesSection.current?.scrollIntoView({ block: "center" });
    updatesSection.current?.querySelector<HTMLElement>("[data-update-action]")?.focus();
  }, [showUpdates]);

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

  const checkForUpdates = async () => {
    if (checkingUpdate) return;
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const res = await updates.check();
      setAsked(true);
      setAppVer(res.current_version);
    } catch (e) {
      setAsked(false);
      setUpdateError(messageOf(e));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const loadOlder = async () => {
    setOlder("loading");
    try {
      setOlder(await api.listReleases());
    } catch (e) {
      setOlder({ error: messageOf(e) });
    }
  };

  const openRelease = async (url: string) => {
    try {
      await api.openReleaseUrl(url);
    } catch (e) {
      toast.show({ tone: "error", message: `${s.openReleaseFailed} ${messageOf(e)}` });
    }
  };

  const updateDate = formatDate(updateResult?.published_at, locale);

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
                const low = Object.keys(contrastFixes(def)).length > 0;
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

          <section ref={updatesSection} className={styles.section}>
            <div className={styles.updateHead}>
              <div className={styles.updateTitleWrap}>
                <h3 className={styles.heading}>{s.updates}</h3>
                {appVer && <span className={styles.ver}>{s.version(appVer)}</span>}
              </div>
              <Button onClick={checkForUpdates} disabled={checkingUpdate}>
                {checkingUpdate && <Spinner size={14} />}
                {checkingUpdate ? s.checkingUpdates : s.checkUpdates}
              </Button>
            </div>

            {updateError && (
              <p className={cx(styles.updateStatus, styles.updateErr)} role="status">
                {s.checkFailed} {updateError}
              </p>
            )}

            {updateResult && updateResult.status === "up_to_date" && (
              <p className={styles.updateStatus} role="status">
                {isAheadOfRelease(updateResult.current_version, updateResult.latest_version)
                  ? s.aheadOfRelease(updateResult.current_version, updateResult.latest_version!)
                  : s.upToDate(updateResult.current_version)}
              </p>
            )}

            {updateResult && updateResult.status === "no_releases" && (
              <p className={styles.updateStatus} role="status">
                {s.noReleases}
              </p>
            )}

            {updateResult && updateResult.status === "update_available" && (
              <div className={styles.updateBox} role="status">
                <div className={styles.updateTitle}>
                  {s.updateAvailable(updateResult.latest_version ?? "")}
                </div>
                {updateResult.installable && <p className={styles.olderNote}>{s.updateKeeps}</p>}
                {(updateResult.release_name || updateDate) && (
                  <div className={styles.updateMeta}>
                    {[updateResult.release_name, updateDate].filter(Boolean).join(" · ")}
                  </div>
                )}
                {updateResult.notes && (
                  <details className={styles.skipped}>
                    <summary>
                      <Icon name="chevron-down" size={14} className={styles.caret} />
                      {s.releaseNotes}
                    </summary>
                    <pre className={styles.updateNotes}>{updateResult.notes}</pre>
                  </details>
                )}
                <div className={styles.updateActions}>
                  {updateResult.installable && (
                    <Button
                      data-update-action
                      variant="primary"
                      size="sm"
                      onClick={() => setInstalling(updateResult.latest_version)}
                    >
                      {s.updateNow}
                    </Button>
                  )}
                  {updateResult.download_url && !updateResult.installable && (
                    <Button
                      data-update-action
                      variant="primary"
                      size="sm"
                      title={updateResult.asset_name ?? undefined}
                      onClick={() => void openRelease(updateResult.download_url!)}
                    >
                      {s.downloadUpdate}
                    </Button>
                  )}
                  {updateResult.release_url && (
                    <Button
                      data-update-action
                      variant={updateResult.download_url ? "ghost" : "primary"}
                      size="sm"
                      onClick={() => void openRelease(updateResult.release_url!)}
                    >
                      {s.viewRelease}
                    </Button>
                  )}
                </div>
              </div>
            )}

            <div className={styles.updateRow}>
              <Switch checked={checkOnLaunch} onChange={updates.setCheckOnLaunch} label={s.checkOnLaunch} />
              <p className={styles.updateMeta}>{s.checkOnLaunchHint}</p>
            </div>

            <div className={styles.updateRow}>
              {!Array.isArray(older) && (
                <Button variant="ghost" size="sm" disabled={older === "loading"} onClick={() => void loadOlder()}>
                  {older === "loading" && <Spinner size={14} />}
                  {older === "loading" ? s.olderLoading : s.olderVersions}
                </Button>
              )}
              {older && typeof older === "object" && !Array.isArray(older) && (
                <p className={cx(styles.updateStatus, styles.updateErr)} role="status">{s.olderFailed} {older.error}</p>
              )}
              {Array.isArray(older) && <OlderVersions list={older} onOpen={(url) => void openRelease(url)} onInstall={setGoingBack} />}
            </div>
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
      {goingBack && (
        <ConfirmDialog
          title={s.olderConfirm(goingBack)}
          body={s.olderKeeps}
          confirmLabel={s.olderGo}
          onConfirm={() => {
            setInstalling(goingBack);
            setGoingBack(null);
          }}
          onCancel={() => setGoingBack(null)}
        />
      )}
      {installing && <UpdateDialog version={installing} onClose={() => setInstalling(null)} />}
    </>
  );
}

interface OlderVersionsProps {
  list: ReleaseEntry[];
  onOpen(url: string): void;
  onInstall(version: string): void;
}

function OlderVersions({ list, onOpen, onInstall }: OlderVersionsProps) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  if (list.length === 0) return <p className={styles.updateStatus} role="status">{s.olderNone}</p>;
  return (
    <div className={styles.updateBox} data-testid="older-versions">
      <p className={styles.olderNote}>{s.olderKeeps}</p>
      {!list.some((r) => r.installable) && <p className={styles.olderNote}>{s.olderInstall}</p>}
      <ul className={styles.older}>
        {list.map((r) => (
          <li key={r.version}>
            <span className={styles.updateTitle}>{r.version}</span>
            <span className={styles.updateMeta}>
              {[formatDate(r.published_at, locale), r.current && s.installedVersion].filter(Boolean).join(" · ")}
            </span>
            <OlderAction r={r} onOpen={onOpen} onInstall={onInstall} />
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Installs, downloads or shows a version, whichever is the most this copy can do with it. */
function OlderAction({ r, onOpen, onInstall }: { r: ReleaseEntry } & Omit<OlderVersionsProps, "list">) {
  const s = useStrings(strings);
  if (r.installable && !r.current) {
    return (
      <Button size="sm" aria-label={s.installOlderVersion(r.version)} onClick={() => onInstall(r.version)}>
        {s.installOlder}
      </Button>
    );
  }
  const download = r.installable ? null : r.download_url;
  return (
    <Button
      size="sm"
      title={download ? (r.asset_name ?? undefined) : undefined}
      aria-label={download ? s.downloadVersion(r.version) : s.viewVersion(r.version)}
      onClick={() => onOpen(download ?? r.release_url)}
    >
      {download ? s.downloadUpdate : s.viewRelease}
    </Button>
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
