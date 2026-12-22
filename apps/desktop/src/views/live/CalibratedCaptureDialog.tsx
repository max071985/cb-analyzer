import type { CaptureTarget } from "../../state/cameraWatch";
import { useEffect, useState } from "react";
import { useStore } from "../../state/SessionProvider";
import { api } from "../../api";
import { isCalibratedVideo, readReferenceScale, sameScale, type UvcScale } from "../../captureMethods";
import type { BoardSide } from "../../types";
import { Button, Dialog, Field, Icon, NumberInput, Switch } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { CameraStage, useCameraStream } from "./CameraStage";
import styles from "./CameraSnapshotDialog.module.css";
import { strings } from "./strings";
import { clipFinding, COLOUR_LIMIT, FLAT_LIMIT, usePreflight } from "./usePreflight";
import { useUvcCalibration } from "./useUvcCalibration";

export interface CalibratedCaptureDialogProps {
  defaultStem?: string;
  /** The capture becomes the side's reference rather than being inspected. */
  asReference?: boolean;
  /** The side's current reference, to check the capture will be comparable with it. */
  reference?: {
    profileId: string;
    side: BoardSide;
    file: string | null | undefined;
  };
  /** Where the capture belongs; `reference` or the session's board and side when omitted. */
  target?: CaptureTarget;
  /** Receives the calibrated `.fff` and the scale it was mapped onto; omit to offer only "Save .fff…". */
  onImportCapture?: (localPath: string, scale: UvcScale, target?: CaptureTarget) => void | Promise<void>;
  onClose(): void;
}

type Tone = "ok" | "warn" | "error" | "wait";
interface Check {
  id: string;
  tone: Tone;
  text: string;
  action?: { label: string; run: () => void };
}

/** `undefined` while loading, `null` when there is no reference. */
function useReferenceModel(reference: CalibratedCaptureDialogProps["reference"]): string | null | undefined {
  const [model, setModel] = useState<string | null | undefined>(undefined);
  const profileId = reference?.profileId;
  const side = reference?.side;
  const file = reference?.file;
  useEffect(() => {
    if (!profileId || !side || !file) {
      setModel(null);
      return;
    }
    let off = false;
    setModel(undefined);
    api
      .getGoldenPreview(profileId, side)
      .then((p) => !off && setModel(p.camera_model))
      .catch(() => !off && setModel(null));
    return () => {
      off = true;
    };
  }, [profileId, side, file]);
  return model;
}

/**
 * Calibrated video capture: averages a burst of grayscale (White Hot) USB video frames from the
 * FLIR C5 and maps them onto the locked on-camera scale, producing a radiometric `.fff`. A live
 * checklist says what to change on the camera or in the dialog before capturing.
 */
export function CalibratedCaptureDialog({
  defaultStem = "capture",
  asReference = false,
  reference,
  target,
  onImportCapture,
  onClose,
}: CalibratedCaptureDialogProps) {
  const s = useStrings(strings);
  const stream = useCameraStream();
  const uvcCal = useUvcCalibration();
  const { cam, live } = stream;
  const stats = usePreflight(stream.videoRef, live, uvcCal.maskHud);
  const store = useStore();
  const refModel = useReferenceModel(reference);
  const stem = `${defaultStem}-uvc`;
  const scale: UvcScale = { tMin: uvcCal.tMin, tMax: uvcCal.tMax };
  const refScale = reference ? readReferenceScale(reference.profileId, reference.side, reference.file) : null;

  const checks: Check[] = [];

  // 1. Video from the camera
  checks.push(
    live
      ? { id: "video", tone: "ok", text: s.chkVideoOk }
      : {
          id: "video",
          tone: cam.state === "starting" ? "wait" : "error",
          text: cam.state === "starting" ? s.starting : s.chkVideoOff,
        },
  );

  // 2. The FLIR is the selected camera
  const label = stream.devices.find((d) => d.deviceId === stream.activeId)?.label ?? "";
  if (live) {
    checks.push(
      /flir/i.test(label)
        ? { id: "device", tone: "ok", text: s.chkDeviceOk(label) }
        : {
            id: "device",
            tone: "warn",
            text: label ? s.chkDeviceOther(label) : s.chkDeviceUnknown,
          },
    );
  }

  // 3–5. What the picture looks like
  if (live && stats) {
    checks.push(
      stats.colourFrac > COLOUR_LIMIT
        ? {
            id: "colour",
            tone: "error",
            text: s.chkColour(Math.round(stats.colourFrac * 100)),
          }
        : { id: "colour", tone: "ok", text: s.chkGrayOk },
    );
    if (stats.lumaStd < FLAT_LIMIT) checks.push({ id: "flat", tone: "warn", text: s.chkFlat });
    if (stats.colourFrac <= COLOUR_LIMIT) {
      const clip = clipFinding(stats);
      if (clip) {
        checks.push({
          id: "clip",
          tone: "warn",
          text:
            clip.end === "high"
              ? clip.spot
                ? s.chkSpotHigh
                : s.chkClipHigh(clip.pct)
              : clip.spot
                ? s.chkSpotLow
                : s.chkClipLow(clip.pct),
        });
      } else if (stats.lumaStd >= FLAT_LIMIT) {
        checks.push({ id: "clip", tone: "ok", text: s.chkClipOk });
      }
    }
  } else if (live) {
    checks.push({ id: "colour", tone: "wait", text: s.chkLooking });
  }

  // 6. The scale entered here
  checks.push(
    uvcCal.validRange
      ? {
          id: "scale",
          tone: "ok",
          text: s.chkScaleOk(uvcCal.tMin, uvcCal.tMax),
        }
      : { id: "scale", tone: "error", text: s.uvcRangeInvalid },
  );

  // 7. Comparable with the reference
  if (asReference) {
    checks.push({
      id: "ref",
      tone: "ok",
      text: s.chkRefNew(uvcCal.tMin, uvcCal.tMax),
    });
  } else if (refModel === undefined) {
    checks.push({ id: "ref", tone: "wait", text: s.chkRefLoading });
  } else if (refModel !== null && !isCalibratedVideo(refModel)) {
    checks.push({ id: "ref", tone: "warn", text: s.chkRefOtherMethod });
  } else if (refModel !== null && refScale && !sameScale(refScale, scale)) {
    checks.push({
      id: "ref",
      tone: "warn",
      text: s.chkRefScaleDiffers(refScale.tMin, refScale.tMax),
      action: {
        label: s.useRefScale,
        run: () => {
          uvcCal.setTMin(refScale.tMin);
          uvcCal.setTMax(refScale.tMax);
        },
      },
    });
  } else if (refModel !== null && refScale) {
    checks.push({ id: "ref", tone: "ok", text: s.chkRefScaleOk });
  } else if (refModel !== null) {
    checks.push({ id: "ref", tone: "warn", text: s.chkRefScaleUnknown });
  }

  // The backend refuses these anyway, so do not let the capture start.
  const blocked = !live || !uvcCal.validRange || (stats !== null && stats.colourFrac > COLOUR_LIMIT);

  const captureAndImport = () => {
    if (!onImportCapture) return;
    const rec = store.current;
    const to =
      target ??
      (reference
        ? { boardId: reference.profileId, side: reference.side }
        : rec
          ? { boardId: rec.profile.id, side: store.state.side }
          : undefined);
    void uvcCal.captureAndImport(stream.videoRef.current, stem, (path, used) => onImportCapture(path, used, to));
  };

  const scaleBox = (
    <div className={styles.flirBox}>
      <div className={styles.flirHead}>
        <span className={styles.flirTitle}>{s.calScaleTitle}</span>
        <span className={styles.flirStatus}>{s.calScaleHelp}</span>
      </div>
      <div className={styles.uvcCalGrid}>
        <Field label={s.uvcTMin}>
          <NumberInput value={uvcCal.tMin} onChange={uvcCal.setTMin} min={-40} max={499} step={1} suffix="°C" />
        </Field>
        <Field label={s.uvcTMax}>
          <NumberInput value={uvcCal.tMax} onChange={uvcCal.setTMax} min={-39} max={500} step={1} suffix="°C" />
        </Field>
        <Switch checked={uvcCal.maskHud} label={s.uvcMaskHud} onChange={uvcCal.setMaskHud} />
      </div>
    </div>
  );

  return (
    <Dialog
      title={s.calDialogTitle}
      size="lg"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{s.close}</Button>
          {cam.state === "off" || cam.state === "error" ? (
            <Button onClick={stream.start}>{s.start}</Button>
          ) : (
            <Button onClick={stream.stop}>{s.stop}</Button>
          )}
          <Button
            disabled={blocked || uvcCal.capturing}
            onClick={() => void uvcCal.captureAndSave(stream.videoRef.current, stem)}
          >
            {s.saveUvcFff}
          </Button>
          {onImportCapture && (
            <Button
              variant="primary"
              icon="camera"
              disabled={blocked || uvcCal.capturing}
              onClick={captureAndImport}
            >
              {uvcCal.capturing ? s.capturingUvcFff : asReference ? s.calCaptureReference : s.calCaptureInspect}
            </Button>
          )}
        </>
      }
    >
      <div className={styles.split}>
        <div className={cx(styles.root, styles.splitMedia)}>
          <CameraStage stream={stream} />
          {scaleBox}
        </div>

        <div className={styles.root}>
          <div className={styles.flirBox}>
            <div className={styles.flirHead}>
              <span className={styles.flirTitle}>{s.calSetupTitle}</span>
            </div>
            <ol className={styles.steps}>
              <li>{s.calStepMode}</li>
              <li>{s.calStepPalette}</li>
              <li>{s.calStepMeasure}</li>
              <li>{s.calStepScale}</li>
            </ol>
          </div>

          <div className={styles.flirBox} aria-live="polite">
            <div className={styles.flirHead}>
              <span className={styles.flirTitle}>{s.chkTitle}</span>
              <span className={cx(styles.flirStatus, !blocked && styles.flirOk)}>
                {blocked ? s.chkBlocked : s.chkReady}
              </span>
            </div>
            <ul className={styles.checks}>
              {checks.map((c) => (
                <li key={c.id} className={styles.check} data-tone={c.tone} data-check={c.id}>
                  <span className={styles.checkIcon} aria-hidden>
                    {c.tone === "ok" ? (
                      <Icon name="check" size={14} />
                    ) : c.tone === "wait" ? (
                      <span className={styles.dot} />
                    ) : (
                      <Icon name={c.tone === "error" ? "close" : "warning"} size={14} />
                    )}
                  </span>
                  <span>
                    {c.text}
                    {c.action && (
                      <>
                        {" "}
                        <button type="button" className={styles.linkBtn} onClick={c.action.run}>
                          {c.action.label}
                        </button>
                      </>
                    )}
                  </span>
                </li>
              ))}
            </ul>
          </div>
          <p className={styles.flirStatus}>{s.calStandNote}</p>
        </div>
      </div>
    </Dialog>
  );
}
