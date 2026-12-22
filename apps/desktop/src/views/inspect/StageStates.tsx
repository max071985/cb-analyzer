import { formatReason, useI18n } from "../../i18n";
import { Button, Dialog, Kbd, Segmented, Spinner } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import type { AlignmentMode, BoardSide } from "../../types";
import type { BusyKind } from "../../state/session";
import type { CaptureGuide } from "./guide";
import { strings } from "./strings";
import styles from "./StageStates.module.css";

export function NoBoards({ onNew, onImport }: { onNew: () => void; onImport: () => void }) {
  const s = useStrings(strings);
  return (
    <div className={styles.state} data-testid="state-no-boards">
      <h2 className={styles.title}>{s.noBoardsTitle}</h2>
      <p className={styles.body}>{s.noBoardsBody}</p>
      <div className={styles.actions}>
        <Button variant="primary" onClick={onNew} data-autofocus>
          {s.newBoard}
        </Button>
        <Button onClick={onImport}>{s.importBoard}</Button>
      </div>
    </div>
  );
}

export function NeedReference({
  side,
  onChoose,
  onOpenCamera,
  onCalibrated,
}: {
  side: BoardSide;
  onChoose: () => void;
  onOpenCamera?: () => void;
  /** Opens the calibrated video capture method. */
  onCalibrated?: () => void;
}) {
  const s = useStrings(strings);
  return (
    <div className={cx(styles.state, styles.drop)} data-testid="state-need-reference">
      <h2 className={styles.title}>{s.needRefTitle(side)}</h2>
      <p className={styles.body}>{s.needRefBody}</p>
      <div className={styles.actions}>
        <Button variant="primary" onClick={onChoose}>
          {s.chooseReference}
        </Button>
        {onOpenCamera && (
          <Button variant="ghost" icon="camera" onClick={onOpenCamera}>
            {s.cameraSnapshot}
          </Button>
        )}
        {onCalibrated && (
          <Button variant="ghost" icon="camera" onClick={onCalibrated}>
            {s.calibratedVideo}
          </Button>
        )}
      </div>
    </div>
  );
}

export interface ReadyProps {
  side: BoardSide;
  mode: AlignmentMode;
  soakSeconds: number;
  watching: boolean;
  warming: boolean;
  onChoose: () => void;
  onWatch: () => void;
  onWarm: () => void;
  onMode: (m: AlignmentMode) => void;
  onOpenCamera?: () => void;
  /** Opens the calibrated video capture method. */
  onCalibrated?: () => void;
}

export function Ready(p: ReadyProps) {
  const s = useStrings(strings);
  return (
    <div className={cx(styles.state, styles.drop)} data-testid="state-ready">
      <h2 className={styles.title}>{s.readyTitle}</h2>
      <p className={styles.body}>{s.readyBody(p.side)}</p>
      <div className={styles.actions}>
        <Button variant="primary" onClick={p.onChoose}>
          {s.chooseCapture}
        </Button>
        <Kbd>O</Kbd>
      </div>
      <div className={styles.quiet}>
        {!p.watching && (
          <Button variant="ghost" size="sm" onClick={p.onWatch}>
            {s.watchFolder}
          </Button>
        )}
        {!p.warming && (
          <Button variant="ghost" size="sm" onClick={p.onWarm}>
            {s.warmUp(p.soakSeconds)}
          </Button>
        )}
        {p.onOpenCamera && (
          <Button variant="ghost" size="sm" icon="camera" onClick={p.onOpenCamera}>
            {s.cameraSnapshot}
          </Button>
        )}
        {p.onCalibrated && (
          <Button variant="ghost" size="sm" icon="camera" onClick={p.onCalibrated}>
            {s.calibratedVideo}
          </Button>
        )}
        <Segmented
          size="sm"
          label={s.modeLabel}
          value={p.mode}
          onChange={p.onMode}
          options={[
            { value: "handheld", label: s.handheld },
            { value: "fixed", label: s.stand },
          ]}
        />
      </div>
    </div>
  );
}

export function Busy({ kind }: { kind: BusyKind }) {
  const s = useStrings(strings);
  const text = kind === "reference" ? s.busyReference : kind === "align" ? s.busyAlign : s.busyInspect;
  return (
    <div className={styles.state} role="status" data-testid="state-busy">
      <Spinner size={22} />
      <p className={styles.body}>{text}</p>
    </div>
  );
}

/** Floats over a dimmed previous result. */
export function BusyChip({ kind }: { kind: BusyKind }) {
  const s = useStrings(strings);
  const text = kind === "reference" ? s.busyReference : kind === "align" ? s.busyAlign : s.busyInspect;
  return (
    <div className={styles.chip} role="status" data-testid="state-busy">
      <Spinner size={16} />
      {text}
    </div>
  );
}

export interface ErrorStateProps {
  kind: BusyKind | null;
  message: string;
  /** Specific steps for this failure; `id: "other"` falls back to the general hint. */
  guide: CaptureGuide;
  onChoose: () => void;
  /** Present when the same file can simply be run again. */
  onRetry?: () => void;
  timedOut?: boolean;
  /** Present when an earlier result can be shown again. */
  onBack?: () => void;
  /** Present when the same file can be run again in Stand mode. */
  onRetryStand?: () => void;
  /** Take the next capture with the camera instead of choosing a file. */
  onOpenCamera?: () => void;
  /** Opens the calibrated video capture method. */
  onCalibrated?: () => void;
}

export function ErrorState({ kind, message, guide, onChoose, onRetry, timedOut, onBack, onRetryStand, onOpenCamera, onCalibrated }: ErrorStateProps) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const specific = guide.id !== "other";
  // advice about the file does not fit when the file was not the problem
  const fileHint = !timedOut && !/\bchanged\b/i.test(message);
  return (
    <div className={styles.state} role="alert" data-testid="state-error" data-guide={guide.id}>
      <h2 className={styles.title}>{specific ? guide.title : kind === "reference" ? s.errReference : s.errInspect}</h2>
      {specific ? (
        <>
          <ol className={styles.steps} aria-label={s.whatToCheck}>
            {guide.steps.map((step) => (
              <li key={step}>{step}</li>
            ))}
          </ol>
          <p className={styles.raw}>{message}</p>
        </>
      ) : (
        <>
          <p className={styles.detail}>{formatReason(message, locale)}</p>
          {fileHint && <p className={styles.body}>{s.errHint}</p>}
        </>
      )}
      <div className={styles.actions}>
        {/* choosing another capture comes first: forcing a poor one through is how faults get missed */}
        <Button variant="primary" onClick={onChoose}>
          {s.chooseAnother}
        </Button>
        {onRetry && <Button onClick={onRetry}>{s.retry}</Button>}
        {guide.retryStand && onRetryStand && <Button onClick={onRetryStand}>{s.retryStand}</Button>}
        {onBack && <Button onClick={onBack}>{s.lastResult}</Button>}
      </div>
      {(onOpenCamera || onCalibrated) && (
        <div className={styles.quiet}>
          {onOpenCamera && (
            <Button variant="ghost" size="sm" icon="camera" onClick={onOpenCamera}>
              {s.cameraSnapshot}
            </Button>
          )}
          {onCalibrated && (
            <Button variant="ghost" size="sm" icon="camera" onClick={onCalibrated}>
              {s.calibratedVideo}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

export interface PoorMatchDialogProps {
  guide: CaptureGuide;
  message: string;
  /** Compare it anyway. */
  onProceed: () => void;
  /** Drop the capture and go back to the view from before it. */
  onCancel: () => void;
}

/** Warns that a capture hardly matches the reference (wrong side or board profile, most likely)
 *  and lets the user compare it anyway or drop it. */
export function PoorMatchDialog({ guide, message, onProceed, onCancel }: PoorMatchDialogProps) {
  const s = useStrings(strings);
  return (
    <Dialog
      title={guide.title}
      size="sm"
      onClose={onCancel}
      footer={
        <>
          <Button data-autofocus onClick={onCancel}>
            {s.poorMatchCancel}
          </Button>
          <Button variant="primary" onClick={onProceed} data-testid="poor-match-proceed">
            {s.poorMatchProceed}
          </Button>
        </>
      }
    >
      <div role="alert" data-testid="poor-match">
        <ol className={styles.steps} aria-label={s.whatToCheck}>
          {guide.steps.map((step) => (
            <li key={step}>{step}</li>
          ))}
        </ol>
        <p className={styles.body}>{s.poorMatchConsequence}</p>
        <p className={styles.raw}>{message}</p>
      </div>
    </Dialog>
  );
}
