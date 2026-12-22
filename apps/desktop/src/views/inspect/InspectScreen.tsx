import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n";
import { safeFileStem, saveCanvasSnapshot } from "../../snapshot";
import { alignPictures } from "../../state/results";
import { hasReference, otherSide, resultKey } from "../../state/session";
import { useSessionState, useStore } from "../../state/SessionProvider";
import { strings as shellStrings } from "../../state/strings";
import type { BoardSide, InspectionPayload } from "../../types";
import { useToast } from "../../ui";
import { useStrings } from "../../useStrings";
import { CalibratedCaptureDialog } from "../live/CalibratedCaptureDialog";
import { CameraSnapshotDialog } from "../live/CameraSnapshotDialog";
import { captureGuide } from "./guide";
import { ManualAlign } from "./ManualAlign";
import { Panel } from "./Panel";
import { LAYERS, ResultViewer, type Layer, type ResultViewerHandle } from "./ResultViewer";
import { Busy, BusyChip, ErrorState, NoBoards, NeedReference, PoorMatchDialog, Ready } from "./StageStates";
import { strings } from "./strings";
import styles from "./InspectScreen.module.css";

const serials = new WeakMap<object, number>();
let nextSerial = 1;
/** Identity of one inspection payload, so selection and zoom never outlive their result. */
const serial = (p: InspectionPayload) => {
  let n = serials.get(p);
  if (!n) serials.set(p, (n = nextSerial++));
  return n;
};

export interface InspectScreenProps {
  onNewBoard: () => void;
}

export function InspectScreen({ onNewBoard }: InspectScreenProps) {
  const store = useStore();
  const st = useSessionState();
  const s = useStrings(strings);
  const { locale } = useI18n();
  const toast = useToast();
  const rec = st.boards.find((b) => b.profile.id === st.boardId) ?? null;
  const side = st.side;
  const id = rec?.profile.id ?? "";
  const key = resultKey(id, side);
  const payload = rec ? st.results[key] : undefined;
  const pending = st.pending[key];
  const error = st.errors[key];
  const rid = payload ? `${key}#${serial(payload)}` : "";
  const stale = !!payload && !!st.stale[key];
  const shellS = useStrings(shellStrings);

  const [layer, setLayer] = useState<Layer>("heat");
  const [sel, setSel] = useState<{ rid: string; id: number } | null>(null);
  const [hoverId, setHoverId] = useState<number | null>(null);
  /** Align by hand, pinned to the result it was opened on. */
  const [aligning, setAligning] = useState<{ payload: InspectionPayload; boardId: string; side: BoardSide } | null>(null);
  const [want, setWant] = useState<{ key: string; id: number } | null>(null);
  /** Which camera capture method is open: the snapshot/USB-import dialog or calibrated video. */
  const [camera, setCamera] = useState<null | "snapshot" | "calibrated">(null);
  const viewerRef = useRef<ResultViewerHandle>(null);

  const saveSnapshot = useCallback(async () => {
    if (!viewerRef.current || !rec) return;
    try {
      const canvas = await viewerRef.current.captureSnapshot();
      const stem = safeFileStem(`${rec.profile.name || "inspection"}-${side}-${layer}`, "inspection");
      const out = await saveCanvasSnapshot(canvas, stem, s.snapshotTitle);
      if (out) toast.show({ tone: "ok", message: s.snapshotSaved(out) });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: s.snapshotFailed(msg) });
    }
  }, [rec, side, layer, s, toast]);

  // Corners must never land on another capture: close as soon as that result is gone.
  useEffect(() => {
    if (!aligning) return;
    const k = resultKey(aligning.boardId, aligning.side);
    if (st.results[k] === aligning.payload && !st.stale[k]) return;
    setAligning(null);
    toast.show({ tone: "error", message: shellS.manualReplaced });
  }, [aligning, st.results, st.stale, toast, shellS]);

  const openAlign = () => {
    if (rec && payload && !stale) setAligning({ payload, boardId: id, side });
  };

  // finding to open on arrival after "Also on the back: no. 2"
  useEffect(() => {
    if (want && want.key === key && payload) {
      setSel({ rid, id: want.id });
      setWant(null);
    }
  }, [want, key, payload, rid]);

  const selectedId = sel && sel.rid === rid ? sel.id : null;
  const select = (n: number | null) => setSel(n === null ? null : { rid, id: n });

  // ---- shortcuts: one listener, always the latest closure -----------------------------------
  const latest = useRef<(e: KeyboardEvent) => void>(() => {});
  latest.current = (e) => {
    if (e.defaultPrevented) return;
    const t = e.target;
    if (t instanceof Element && (t.closest("input, textarea, select, [contenteditable='true']") || (t as HTMLElement).isContentEditable)) return;
    if (document.querySelector("dialog[open], [role=menu], [aria-haspopup][aria-expanded='true']")) return;
    if (!rec || e.altKey) return;
    if (e.ctrlKey || e.metaKey) {
      if (e.code === "KeyE" && payload && !pending) {
        e.preventDefault();
        if (!stale) void store.exportReport();
      } else if (e.code === "KeyS" && payload && !pending) {
        e.preventDefault();
        void saveSnapshot();
      }
      return;
    }
    const ready = !!payload && !pending && !error;
    const digit = /^(?:Digit|Numpad)([1-5])$/.exec(e.code);
    if (e.code === "KeyO") {
      e.preventDefault();
      void store.chooseCapture();
    } else if (e.code === "KeyF") {
      e.preventDefault();
      store.flipSide();
    } else if (digit && ready) {
      setLayer(LAYERS[Number(digit[1]) - 1]);
    } else if ((e.code === "ArrowDown" || e.code === "ArrowUp") && ready && payload!.report.anomalies.length) {
      const list = payload!.report.anomalies;
      const i = list.findIndex((a) => a.id === selectedId);
      const dir = e.code === "ArrowDown" ? 1 : -1;
      const next = i < 0 ? (dir === 1 ? 0 : list.length - 1) : (i + dir + list.length) % list.length;
      e.preventDefault();
      select(list[next].id);
    } else if (e.code === "Escape" && selectedId !== null) {
      e.preventDefault();
      select(null);
    }
  };
  useEffect(() => {
    const f = (e: KeyboardEvent) => latest.current(e);
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, []);

  // ---- which state ---------------------------------------------------------------------------
  if (!st.loaded) return <div className={styles.screen} />;
  if (!rec) return <div className={styles.screen}><NoBoards onNew={onNewBoard} onImport={() => void store.importBoard()} /></div>;

  const choose = () => void store.chooseCapture();
  const openSnapshot = () => setCamera("snapshot");
  const openCalibrated = () => setCamera("calibrated");
  const stem = `${rec.profile.name || "board"}-${side}-camera`;
  const cameraDialog =
    camera === "snapshot" ? (
      <CameraSnapshotDialog
        defaultStem={stem}
        onImportCapture={(path, target) => {
          setCamera(null);
          store.inspectPath(path, { target });
        }}
        onClose={() => setCamera(null)}
      />
    ) : camera === "calibrated" ? (
      <CalibratedCaptureDialog
        defaultStem={stem}
        asReference={!hasReference(rec, side)}
        reference={{ profileId: id, side, file: side === "front" ? rec.golden_front_file : rec.golden_back_file }}
        onImportCapture={(path, scale, target) => {
          setCamera(null);
          store.inspectPath(path, { scale, target });
        }}
        onClose={() => setCamera(null)}
      />
    ) : null;
  const warming = !!st.warm;
  const watching = !!st.watchDir;

  const guide = error ? captureGuide(error.message, locale, { mode: error.mode, hasPath: !!error.path }) : null;
  // A poor match is a warning over the view from before the capture, not an error screen.
  const poorMatch = !!error && !pending && guide?.id === "poorMatch";
  // keyed, so an open dialog keeps its corners when the screen behind it changes
  const overlays = (
    <Fragment key="overlays">
      {cameraDialog}
      {aligning && (
        <ManualAlign
          {...alignPictures(aligning.payload)}
          onClose={() => setAligning(null)}
          onApply={(u, g) => {
            setAligning(null);
            store.runManual(
              { boardId: aligning.boardId, side: aligning.side, inspectionId: aligning.payload.inspection_id },
              u,
              g,
            );
          }}
        />
      )}
      {poorMatch && error && guide && (
        <PoorMatchDialog
          guide={guide}
          message={error.message}
          onProceed={() => store.proceedPoorMatch(id, side)}
          onCancel={() => store.cancelPoorMatch(id, side)}
        />
      )}
    </Fragment>
  );

  if (error && guide && !pending && !poorMatch) {
    return (
      <div className={styles.screen}>
        <ErrorState
          kind={error.kind}
          message={error.message}
          guide={guide}
          timedOut={error.timedOut}
          onChoose={choose}
          onRetry={error.path && error.kind !== "align" ? () => store.retryCapture(id, side) : undefined}
          onBack={payload ? () => store.dismissError(id, side) : undefined}
          onRetryStand={() => store.retryInStand(id, side)}
          onOpenCamera={openSnapshot}
          onCalibrated={openCalibrated}
        />
        {overlays}
      </div>
    );
  }
  if (!hasReference(rec, side) && !pending) {
    return (
      <div className={styles.screen}>
        <NeedReference side={side} onChoose={choose} onOpenCamera={openSnapshot} onCalibrated={openCalibrated} />
        {overlays}
      </div>
    );
  }
  if (!payload) {
    if (pending) {
      return (
        <div className={styles.screen}>
          <Busy kind={pending.kind} />
          {overlays}
        </div>
      );
    }
    return (
      <div className={styles.screen}>
        <Ready
          side={side}
          mode={st.mode}
          soakSeconds={rec.profile.soak_time_s}
          watching={watching}
          warming={warming}
          onChoose={choose}
          onWatch={() => void store.chooseWatch()}
          onWarm={store.startWarm}
          onMode={store.setMode}
          onOpenCamera={openSnapshot}
          onCalibrated={openCalibrated}
        />
        {overlays}
      </div>
    );
  }

  const other = otherSide(side);
  const otherKey = resultKey(id, other);
  const canJumpOther = hasReference(rec, other) && !st.results[otherKey];

  // the settings this result was made with, which may no longer be the board's
  const used = st.origins[key]?.profile ?? rec.profile;

  return (
    <div className={styles.screen} data-testid="state-result" data-rid={rid} data-stale={stale ? "" : undefined}>
      <div className={styles.stageCol}>
        <ResultViewer
          ref={viewerRef}
          key={rid}
          payload={payload}
          zones={used.functional_zones}
          profile={used}
          side={side}
          layer={layer}
          onLayerChange={setLayer}
          selectedId={selectedId}
          hoverId={hoverId}
          onSelect={select}
          onHover={setHoverId}
          onSaveSnapshot={() => void saveSnapshot()}
          dim={!!pending}
        />
        {pending && <BusyChip kind={pending.kind} />}
      </div>
      <div className={styles.panelCol} inert={!!pending}>
        <Panel
          payload={payload}
          side={side}
          through={st.through[id] ?? []}
          history={st.history[id] ?? []}
          selectedId={selectedId}
          onSelect={select}
          hoverId={hoverId}
          onHover={setHoverId}
          onJump={(sd, fid) => {
            setWant({ key: resultKey(id, sd), id: fid });
            store.setSide(sd);
          }}
          soakSeconds={rec.profile.soak_time_s}
          mode={st.mode}
          warming={warming}
          watching={watching}
          otherSide={canJumpOther ? { side: other, pending: !!st.pending[otherKey] } : null}
          onNext={choose}
          onAlign={openAlign}
          stale={stale}
          onReinspect={st.origins[key] ? () => store.reinspect(id, side) : undefined}
          onExport={() => void store.exportReport()}
          onSaveSnapshot={() => void saveSnapshot()}
          onOpenCamera={openSnapshot}
          onCalibrated={openCalibrated}
          onWatch={() => void store.chooseWatch()}
          onWarm={store.startWarm}
          onMode={store.setMode}
          onInspectOther={() => store.setSide(other)}
        />
      </div>

      {overlays}
    </div>
  );
}
