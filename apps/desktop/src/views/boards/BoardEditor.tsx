import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { api } from "../../api";
import { renderBoardPreviewSnapshot, safeFileStem, saveCanvasSnapshot } from "../../snapshot";
import { useStore } from "../../state/SessionProvider";
import { Button, ConfirmDialog, Dialog, Field, Icon, IconButton, NumberInput, Segmented, Select, Spinner, TextInput, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { useI18n } from "../../i18n";
import { useStrings } from "../../useStrings";
import type { AlignmentMode, BoardProfile, BoardSide, BoardZone, GoldenPreviewPayload, ProfileRecord, RectNorm } from "../../types";
import { rememberReferenceScale, type UvcScale } from "../../captureMethods";
import { captureGuide } from "../inspect/guide";
import { CalibratedCaptureDialog } from "../live/CalibratedCaptureDialog";
import { CameraSnapshotDialog } from "../live/CameraSnapshotDialog";
import styles from "./BoardEditor.module.css";
import { blankProfile, keyOf, newZoneId, refFilesOf, setRect, snapshot, toSave, type RefFiles, type Tool, type ZoneKey } from "./draft";
import { errText, strings } from "./strings";
import { ZoneStage, type StageShape, type ZoneStageHandle } from "./ZoneStage";

export interface BoardEditorProps {
  /** null = new board */
  record: ProfileRecord | null;
  initialSide: BoardSide;
  watchDir?: string | null;
  onChooseWatch?: () => void;
  onStopWatch?: () => void;
  onClose(): void;
  onSaved(rec: ProfileRecord): void;
  onReferenceChanged(id: string, side: BoardSide): void;
  onDeleted(id: string): void;
}

interface Preview {
  /** The reference file name this image belongs to; an image for any other file is stale. */
  file: string;
  payload: GoldenPreviewPayload;
}

type Busy = "save" | "reference" | null;

export function BoardEditor({
  record,
  initialSide,
  watchDir = null,
  onChooseWatch,
  onStopWatch,
  onClose,
  onSaved,
  onReferenceChanged,
  onDeleted,
}: BoardEditorProps) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const toast = useToast();
  const store = useStore();

  // The draft belongs to this editor from the first render on. `record` is read once: the parent
  // re-renders with fresh records (after onSaved, after a reference upload) and must not reset it.
  const [first] = useState(() => (record ? structuredClone(record.profile) : blankProfile()));
  const [draft, setDraft] = useState<BoardProfile>(first);
  const [baseline, setBaseline] = useState(() => snapshot(first));
  const [persisted, setPersisted] = useState(!!record);
  const [refFiles, setRefFiles] = useState<RefFiles>(() => refFilesOf(record));
  const [previews, setPreviews] = useState<Partial<Record<BoardSide, Preview>>>({});
  const [loadError, setLoadError] = useState<BoardSide | null>(null);
  const [retry, setRetry] = useState(0);
  const [side, setSide] = useState<BoardSide>(initialSide);
  const [tool, setTool] = useState<Tool>("select");
  const [selected, setSelected] = useState<ZoneKey | null>(null);
  const [busy, setBusy] = useState<Busy>(null);
  const [askDiscard, setAskDiscard] = useState(false);
  const [askDelete, setAskDelete] = useState(false);
  const [cameraOpen, setCameraOpen] = useState(false);
  const [calibratedOpen, setCalibratedOpen] = useState(false);
  /** The last reference that could not be added, shown with steps to fix it. */
  const [refError, setRefError] = useState<{ side: BoardSide; message: string } | null>(null);
  const [savingSnap, setSavingSnap] = useState(false);

  const busyRef = useRef<Busy>(null);
  busyRef.current = busy;
  const sideRef = useRef<BoardSide>(side);
  sideRef.current = side;

  const draftRef = useRef(draft);
  draftRef.current = draft;
  const persistedRef = useRef(persisted);
  persistedRef.current = persisted;
  const stage = useRef<ZoneStageHandle>(null);
  const refFilesRef = useRef(refFiles);
  refFilesRef.current = refFiles;

  // A reference added from outside (a capture dropped on the window) shows up in the record.
  // It is only taken for a side we think is empty, so a late refresh with older data never
  // undoes our own upload.
  const recFront = record?.golden_front_file ?? null;
  const recBack = record?.golden_back_file ?? null;
  const recId = record?.profile.id;
  useEffect(() => {
    if (!recId || recId !== draftRef.current.id) return;
    setRefFiles((r) => {
      const front = r.front ?? recFront;
      const back = r.back ?? recBack;
      return front === r.front && back === r.back ? r : { front, back };
    });
  }, [recId, recFront, recBack]);

  const dirty = snapshot(draft) !== baseline;
  const name = draft.name.trim();
  const sideWord = (x: BoardSide) => (x === "front" ? s.frontLower : s.backLower);

  // Load the reference image for the chosen side. Results are filed per side and per file, so a
  // late answer can never show up under the wrong side.
  const file = refFiles[side];
  const cached = previews[side];
  useEffect(() => {
    if (!persisted || !file || cached?.file === file) return;
    let live = true;
    setLoadError(null);
    api
      .getGoldenPreview(draftRef.current.id, side)
      .then((payload) => {
        // The reference may have been replaced while this was in flight: drop the old answer.
        if (refFilesRef.current[side] === file) setPreviews((m) => ({ ...m, [side]: { file, payload } }));
      })
      .catch(() => {
        if (live) setLoadError(side);
      });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [persisted, file, side, retry]);

  const preview = file && cached?.file === file ? cached.payload : null;
  const failed = !!file && !preview && loadError === side;

  const changeSide = (next: BoardSide) => {
    setSide(next);
    setSelected(null);
  };

  // ---- editing the draft ----

  const rename = (key: ZoneKey, text: string) =>
    setDraft((d) =>
      key === "roi"
        ? d
        : key.startsWith("zone:")
          ? { ...d, functional_zones: d.functional_zones.map((z) => (key === `zone:${z.id}` ? { ...z, name: text } : z)) }
          : { ...d, exclusion_zones: d.exclusion_zones.map((z) => (key === `mask:${z.id}` ? { ...z, name: text } : z)) },
    );

  const remove = (key: ZoneKey) => {
    if (key === "roi") return;
    setDraft((d) =>
      key.startsWith("zone:")
        ? { ...d, functional_zones: d.functional_zones.filter((z) => key !== `zone:${z.id}`) }
        : { ...d, exclusion_zones: d.exclusion_zones.filter((z) => key !== `mask:${z.id}`) },
    );
    setSelected((cur) => (cur === key ? null : cur));
  };

  const create = (kind: "roi" | "zone" | "mask", rect: RectNorm) => {
    if (kind === "roi") {
      setDraft((d) => ({ ...d, board_roi: rect }));
      setSelected("roi");
      return;
    }
    const id = newZoneId(kind);
    const base = { id, side, rect, notes: null };
    if (kind === "zone") {
      setDraft((d) => ({
        ...d,
        functional_zones: [...d.functional_zones, { ...base, name: s.defComponent(d.functional_zones.length + 1), component_class: null }],
      }));
    } else {
      setDraft((d) => ({
        ...d,
        exclusion_zones: [...d.exclusion_zones, { ...base, name: s.defIgnore(d.exclusion_zones.length + 1), component_class: "mask" }],
      }));
    }
    setSelected(keyOf(kind, id));
  };

  const components = draft.functional_zones.filter((z) => z.side === side);
  const ignored = draft.exclusion_zones.filter((z) => z.side === side);
  const shapes: StageShape[] = [
    { key: "roi", kind: "roi", label: s.boardArea, rect: draft.board_roi },
    ...components.map((z): StageShape => ({ key: keyOf("zone", z.id), kind: "zone", label: z.name, rect: z.rect })),
    ...ignored.map((z): StageShape => ({ key: keyOf("mask", z.id), kind: "mask", label: s.ignorePrefix + z.name, rect: z.rect })),
  ];

  // ---- actions ----

  const requestClose = () => {
    if (busy === "save") return;
    if (dirty) setAskDiscard(true);
    else onClose();
  };

  const save = async () => {
    const p = toSave(draftRef.current);
    if (!p.name || busy) return;
    setBusy("save");
    try {
      const rec = await api.saveProfile(p);
      onSaved(rec);
      toast.show({ message: s.saved(p.name), tone: "ok" });
      onClose();
    } catch (e) {
      toast.show({ message: s.saveFailed(errText(e)), tone: "error" });
    } finally {
      setBusy(null);
    }
  };

  const uploadReferenceFromPath = useCallback(
    async (picked: string, target: BoardSide, scale?: UvcScale) => {
      if (busyRef.current) return;
      setBusy("reference");
      try {
        const id = draftRef.current.id;
        if (!persistedRef.current) {
          // A reference belongs to a saved board: save it first, with a default name if there is none.
          const cur = draftRef.current;
          const named = cur.name.trim() ? cur : { ...cur, name: s.defaultName };
          if (named !== cur) setDraft((d) => (d.name.trim() ? d : { ...d, name: s.defaultName }));
          const rec = await api.saveProfile(toSave(named));
          persistedRef.current = true;
          setPersisted(true);
          setBaseline(snapshot(named));
          onSaved(rec);
        }
        const payload = await api.uploadGoldenFromPath(id, target, picked);
        // Only the reference changed in the database: keep the draft the user is editing.
        const fileName = (target === "front" ? payload.record.golden_front_file : payload.record.golden_back_file) ?? picked;
        if (scale) rememberReferenceScale(id, target, fileName, scale);
        setRefFiles((r) => ({ ...r, [target]: fileName }));
        setPreviews((m) => ({ ...m, [target]: { file: fileName, payload } }));
        setLoadError(null);
        setRefError(null);
        onReferenceChanged(id, target);
        toast.show({ message: s.refAdded(sideWord(target)), tone: "ok" });
      } catch (e) {
        const message = errText(e);
        setRefError({ side: target, message });
        toast.show({ message: s.refFailedTitle, tone: "error" });
      } finally {
        setBusy(null);
      }
    },
    [onReferenceChanged, onSaved, s, toast],
  );

  // While BoardEditor is open, route watched-folder captures to the active side's reference.
  useEffect(() => {
    store.setFileInterceptor((path) => {
      void uploadReferenceFromPath(path, sideRef.current);
    });
    return () => store.setFileInterceptor(null);
  }, [store, uploadReferenceFromPath]);

  const chooseCapture = async () => {
    if (busy) return;
    const target = side;
    let picked: string | null;
    try {
      picked = await api.pickJpegFile(s.pickTitle(sideWord(target)));
    } catch (e) {
      toast.show({ message: s.pickFailed(errText(e)), tone: "error" });
      return;
    }
    if (!picked) return;
    await uploadReferenceFromPath(picked, target);
  };

  const savePreviewSnapshot = async () => {
    if (!preview || savingSnap) return;
    setSavingSnap(true);
    try {
      const canvas = await renderBoardPreviewSnapshot(preview.clean_rgb_url, shapes);
      const stem = safeFileStem(`${draft.name || "board"}-${side}-ref`, "board-ref");
      const out = await saveCanvasSnapshot(canvas, stem, s.snapshotTitle);
      if (out) toast.show({ message: s.snapshotSaved(out), tone: "ok" });
    } catch (e) {
      toast.show({ message: s.snapshotFailed(errText(e)), tone: "error" });
    } finally {
      setSavingSnap(false);
    }
  };

  const watchLabel = watchDir ? s.watchingFolder(watchDir.split(/[\\/]+/).filter(Boolean).pop() || watchDir) : s.watchFolder;

  const doDelete = async () => {
    const id = draftRef.current.id;
    setAskDelete(false);
    try {
      await api.deleteProfile(id);
      toast.show({ message: s.deleted(name || draftRef.current.name), tone: "ok" });
      onDeleted(id);
      onClose();
    } catch (e) {
      toast.show({ message: s.deleteFailed(errText(e)), tone: "error" });
    }
  };

  // Escape: cancel a drag first, then deselect, and only then let the dialog handle it.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    if (stage.current?.cancelDrag()) {
      e.preventDefault();
      e.stopPropagation();
    } else if (selected) {
      setSelected(null);
      e.preventDefault();
      e.stopPropagation();
    }
  };

  const noRefAtAll = !refFiles.front && !refFiles.back;
  const ctaPrimary = !persisted && noRefAtAll;
  const hasReferenceUi = !!preview;
  const hints: Record<Tool, string> = { select: s.hintSelect, roi: s.hintRoi, zone: s.hintZone, mask: s.hintMask };
  const sideTitle = side === "front" ? s.zonesFront : s.zonesBack;

  return (
    <>
      <Dialog
        title={record || persisted ? s.titleEdit : s.titleNew}
        size="full"
        onClose={requestClose}
        footer={
          <>
            {persisted && (
              <Button variant="danger" className={styles.deleteBtn} onClick={() => setAskDelete(true)} disabled={busy !== null}>
                {s.delete}
              </Button>
            )}
            <Button onClick={requestClose}>{s.cancel}</Button>
            <Button variant={ctaPrimary ? "secondary" : "primary"} disabled={!name || busy !== null} onClick={save}>
              {busy === "save" ? s.saving : s.save}
            </Button>
          </>
        }
      >
        <div className={styles.root} onKeyDown={onKeyDown}>
          <div className={styles.stageCol}>
            {hasReferenceUi && (
              <div className={styles.strip}>
                <div className={styles.stripRow}>
                  <Segmented
                    size="sm"
                    label={s.toolLabel}
                    value={tool}
                    onChange={setTool}
                    options={[
                      { value: "select", label: s.toolSelect },
                      { value: "roi", label: s.toolRoi },
                      { value: "zone", label: s.toolZone },
                      { value: "mask", label: s.toolMask },
                    ]}
                  />
                  <Button size="sm" icon="camera" disabled={savingSnap} onClick={() => void savePreviewSnapshot()}>
                    {s.saveSnapshot}
                  </Button>
                </div>
                <p className={styles.hint}>{hints[tool]}</p>
              </div>
            )}
            {preview ? (
              <div className={cx(styles.stageWrap, busy === "reference" && styles.dim)}>
                <ZoneStage
                  ref={stage}
                  src={preview.clean_rgb_url}
                  alt={s.refAlt(sideWord(side))}
                  label={s.stageLabel(sideWord(side))}
                  tool={tool}
                  shapes={shapes}
                  selected={selected}
                  onSelect={setSelected}
                  onRect={(key, rect) => setDraft((d) => setRect(d, key, rect))}
                  onCreate={create}
                  onRemove={remove}
                />
                {busy === "reference" && <Working text={s.sendingRef} />}
              </div>
            ) : (
              <div className={styles.center}>
                {busy === "reference" ? (
                  <Working text={s.sendingRef} />
                ) : file && !failed ? (
                  <Working text={s.loadingRef} />
                ) : failed ? (
                  <>
                    <p className={styles.ctaBody}>{s.loadFailed}</p>
                    <Button onClick={() => setRetry((n) => n + 1)}>{s.retry}</Button>
                  </>
                ) : (
                  <>
                    <h3 className={styles.ctaTitle}>{s.ctaTitle(sideWord(side))}</h3>
                    <p className={styles.ctaBody}>{s.ctaBody}</p>
                    <div className={styles.ctaActions}>
                      <Button variant={ctaPrimary ? "primary" : "secondary"} onClick={chooseCapture}>
                        {s.chooseCapture}
                      </Button>
                      {(onChooseWatch || onStopWatch) && (
                        <Button
                          variant="ghost"
                          icon="folder"
                          onClick={watchDir ? onStopWatch : onChooseWatch}
                          title={watchDir ?? undefined}
                        >
                          {watchLabel}
                        </Button>
                      )}
                      <Button variant="ghost" icon="camera" onClick={() => setCameraOpen(true)}>
                        {s.openCamera}
                      </Button>
                      <Button variant="ghost" icon="camera" onClick={() => setCalibratedOpen(true)}>
                        {s.calibratedVideo}
                      </Button>
                    </div>
                    {watchDir && <p className={styles.muted}>{s.watchHint}</p>}
                  </>
                )}
              </div>
            )}
          </div>

          <div className={styles.side}>
            <div className={styles.fields}>
            <Field label={s.name}>
              <TextInput
                data-autofocus
                value={draft.name}
                maxLength={120}
                placeholder={s.namePlaceholder}
                onChange={(e) => setDraft((d) => ({ ...d, name: e.target.value }))}
              />
            </Field>
            <Field label={s.revision}>
              <TextInput
                value={draft.revision}
                maxLength={60}
                placeholder={s.revisionPlaceholder}
                onChange={(e) => setDraft((d) => ({ ...d, revision: e.target.value }))}
              />
            </Field>
            </div>

            <section className={styles.section}>
              <div className={styles.head}>
                <h3 className={styles.h}>{s.reference}</h3>
                <Segmented
                  label={s.side}
                  value={side}
                  onChange={changeSide}
                  options={[
                    { value: "front", label: s.front },
                    { value: "back", label: s.back },
                  ]}
                />
              </div>
              {refError?.side === side &&
                (() => {
                  const g = captureGuide(refError.message, locale, { hasPath: false });
                  return (
                    <div className={styles.refGuide} role="alert" data-guide={g.id}>
                      <p className={styles.refGuideTitle}>{g.id === "other" ? s.refFailedTitle : g.title}</p>
                      {g.steps.length > 0 && (
                        <ol className={styles.refGuideSteps}>
                          {g.steps.map((step) => (
                            <li key={step}>{step}</li>
                          ))}
                        </ol>
                      )}
                      <p className={styles.muted}>{refError.message}</p>
                    </div>
                  );
                })()}
              {file ? (
                <div className={styles.refRow}>
                  <p className={styles.refInfo}>
                    {preview
                      ? s.tempRange(temp(preview.min_c, locale), temp(preview.max_c, locale)) +
                        (preview.camera_model ? ` · ${preview.camera_model}` : "")
                      : s.loadingRef}
                  </p>
                  <div className={styles.refBtns}>
                    <Button size="sm" disabled={busy !== null} aria-label={s.replaceLabel(sideWord(side))} onClick={chooseCapture}>
                      {s.replace}
                    </Button>
                    <IconButton icon="camera" size="sm" label={s.openCamera} onClick={() => setCameraOpen(true)} />
                    <Button size="sm" disabled={busy !== null} onClick={() => setCalibratedOpen(true)}>
                      {s.calibratedVideo}
                    </Button>
                  </div>
                </div>
              ) : (
                <p className={styles.muted}>{s.noRefYet(sideWord(side))}</p>
              )}
            </section>

            {file && (
            <section className={styles.section}>
              <h3 className={styles.h}>{sideTitle}</h3>
              <div className={styles.zones}>
                <ZoneRow
                  label={s.boardArea}
                  note={s.bothSides}
                  kind="roi"
                  selected={selected === "roi"}
                  onSelect={() => {
                    setSelected("roi");
                    stage.current?.focus();
                  }}
                />
                {components.length > 0 && <p className={styles.sub}>{s.components}</p>}
                {components.map((z, i) => (
                  <NamedRow key={z.id} index={i + 1} z={z} kind="zone" selected={selected} onSelect={setSelected} onRename={rename} onRemove={remove} fallback={s.defComponent} />
                ))}
                {ignored.length > 0 && <p className={styles.sub}>{s.ignored}</p>}
                {ignored.map((z, i) => (
                  <NamedRow key={z.id} index={i + 1} z={z} kind="mask" selected={selected} onSelect={setSelected} onRename={rename} onRemove={remove} fallback={s.defIgnore} />
                ))}
                {components.length + ignored.length === 0 && <p className={cx(styles.muted, styles.none)}>{s.noZones}</p>}
              </div>
            </section>
            )}

            <details className={styles.details}>
              <summary className={styles.summary}>
                <span className={styles.h}>{s.detection}</span>
                <Icon name="chevron-down" size={16} className={styles.chev} />
              </summary>
              <div className={styles.detailsBody}>
                <Field label={s.mode} hint={s.modeHint}>
                  <Select value={draft.alignment_mode} onChange={(e) => setDraft((d) => ({ ...d, alignment_mode: e.target.value as AlignmentMode }))}>
                    <option value="handheld">{s.modeHandheld}</option>
                    <option value="fixed">{s.modeFixed}</option>
                  </Select>
                </Field>
                <Field label={s.warmup} hint={s.warmupHint}>
                  <NumberInput
                    value={draft.soak_time_s}
                    min={0}
                    max={3600}
                    step={5}
                    suffix={s.sec}
                    onChange={(n) => setDraft((d) => ({ ...d, soak_time_s: Math.round(n) }))}
                  />
                </Field>
                <Field label={s.hot} hint={s.hotHint}>
                  <NumberInput
                    value={draft.thresholds.hot_rel_delta_c}
                    min={0.1}
                    max={100}
                    step={0.5}
                    suffix={s.degC}
                    onChange={(n) => setDraft((d) => ({ ...d, thresholds: { ...d.thresholds, hot_rel_delta_c: n } }))}
                  />
                </Field>
                <Field label={s.cold} hint={s.coldHint}>
                  <NumberInput
                    value={draft.thresholds.cold_rel_delta_c}
                    min={-100}
                    max={-0.1}
                    step={0.5}
                    suffix={s.degC}
                    onChange={(n) => setDraft((d) => ({ ...d, thresholds: { ...d.thresholds, cold_rel_delta_c: n } }))}
                  />
                </Field>
              </div>
            </details>
          </div>
        </div>
      </Dialog>

      {askDiscard && (
        <ConfirmDialog
          title={s.discardTitle}
          body={s.discardBody}
          confirmLabel={s.discardConfirm}
          cancelLabel={s.keepEditing}
          danger
          onConfirm={() => {
            setAskDiscard(false);
            onClose();
          }}
          onCancel={() => setAskDiscard(false)}
        />
      )}
      {askDelete && (
        <ConfirmDialog
          title={s.deleteTitle(name || draft.name)}
          body={s.deleteBody}
          confirmLabel={s.deleteConfirm}
          danger
          onConfirm={doDelete}
          onCancel={() => setAskDelete(false)}
        />
      )}
      {cameraOpen && (
        <CameraSnapshotDialog
          defaultStem={`${draft.name || "board"}-${side}-camera`}
          onImportCapture={(path) => {
            setCameraOpen(false);
            void uploadReferenceFromPath(path, side);
          }}
          onClose={() => setCameraOpen(false)}
        />
      )}
      {calibratedOpen && (
        <CalibratedCaptureDialog
          defaultStem={`${draft.name || "board"}-${side}-camera`}
          asReference
          onImportCapture={(path, scale) => {
            setCalibratedOpen(false);
            void uploadReferenceFromPath(path, side, scale);
          }}
          onClose={() => setCalibratedOpen(false)}
        />
      )}
    </>
  );
}

function temp(n: number, locale: string): string {
  return n.toLocaleString(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).replace("-", "−");
}

function Working({ text }: { text: string }) {
  return (
    <div className={styles.working} role="status">
      <Spinner size={20} />
      <span>{text}</span>
    </div>
  );
}

interface RowProps {
  label: string;
  note?: string;
  kind: "roi" | "zone" | "mask";
  selected: boolean;
  onSelect(): void;
  children?: React.ReactNode;
}

function ZoneRow({ label, note, kind, selected, onSelect, children }: RowProps) {
  return (
    <div className={styles.row} data-selected={selected} onClick={onSelect}>
      <span className={cx(styles.chip, styles[`chip_${kind}`])} aria-hidden="true" />
      {children ?? (
        <button type="button" className={styles.rowLabel} aria-pressed={selected}>
          {label}
          {note && <span className={styles.rowNote}> · {note}</span>}
        </button>
      )}
    </div>
  );
}

interface NamedProps {
  z: BoardZone;
  index: number;
  kind: "zone" | "mask";
  selected: ZoneKey | null;
  onSelect(k: ZoneKey): void;
  onRename(k: ZoneKey, name: string): void;
  onRemove(k: ZoneKey): void;
  fallback(n: number): string;
}

function NamedRow({ z, index, kind, selected, onSelect, onRename, onRemove, fallback }: NamedProps) {
  const s = useStrings(strings);
  const key = keyOf(kind, z.id);
  return (
    <ZoneRow label={z.name} kind={kind} selected={selected === key} onSelect={() => onSelect(key)}>
      <input
        className={styles.rename}
        aria-label={s.zoneName}
        value={z.name}
        onFocus={() => onSelect(key)}
        onChange={(e) => onRename(key, e.target.value)}
        onBlur={() => {
          if (!z.name.trim()) onRename(key, fallback(index));
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
        }}
      />
      <IconButton icon="trash" size="sm" label={s.deleteZone(z.name)} onClick={() => onRemove(key)} />
    </ZoneRow>
  );
}
