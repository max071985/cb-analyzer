import { useState } from "react";
import { useI18n } from "../../i18n";
import { useStore } from "../../state/SessionProvider";
import { captureVideoFrameCanvas, safeFileStem, saveCanvasSnapshot } from "../../snapshot";
import { Button, Dialog, Field, Select, Switch, useToast } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import { CameraStage, useCameraStream } from "./CameraStage";
import styles from "./CameraSnapshotDialog.module.css";
import { formatTaken } from "./cameraFiles";
import { strings } from "./strings";
import type { CaptureTarget } from "../../state/cameraWatch";
import { useFlirStorage, type ImportOrigin } from "./useFlirStorage";

export interface CameraSnapshotDialogProps {
  defaultStem?: string;
  importActionLabel?: string;
  /** Where an import belongs; the session's board and side when omitted. */
  target?: CaptureTarget;
  onImportCapture?: (localPath: string, target?: CaptureTarget, origin?: ImportOrigin) => void | Promise<void>;
  onClose(): void;
}

function formatSizeKb(bytes: number): string {
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

/**
 * Camera snapshot: a preview PNG from the USB video stream, plus import of the camera's own
 * radiometric files over USB storage. Calibrated video capture is a separate method
 * (`CalibratedCaptureDialog`).
 */
export function CameraSnapshotDialog({
  defaultStem = "camera",
  importActionLabel,
  target,
  onImportCapture,
  onClose,
}: CameraSnapshotDialogProps) {
  const s = useStrings(strings);
  const toast = useToast();
  const { locale } = useI18n();
  const store = useStore();
  const flir = useFlirStorage({
    autoImportDefault: !!onImportCapture,
    getTarget: () => {
      if (target) return target;
      const rec = store.current;
      return rec ? { boardId: rec.profile.id, side: store.state.side } : null;
    },
    onImported: onImportCapture ? (path, to, origin) => onImportCapture(path, to ?? undefined, origin) : undefined,
  });
  const stream = useCameraStream();
  const { cam, live } = stream;
  const [saving, setSaving] = useState(false);

  const saveSnapshot = async () => {
    const video = stream.videoRef.current;
    if (!video || !live || saving) return;
    const canvas = captureVideoFrameCanvas(video);
    if (!canvas) return;
    setSaving(true);
    try {
      const out = await saveCanvasSnapshot(canvas, safeFileStem(defaultStem, "camera"), s.snapshotTitle);
      if (out) toast.show({ tone: "ok", message: s.snapshotSaved(out) });
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: s.snapshotFailed(why) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog
      title={s.cameraDialogTitle}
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
          <Button disabled={!live || saving} onClick={() => void saveSnapshot()}>
            {saving ? s.savingSnapshot : s.savePreviewPng}
          </Button>
          {flir.activeCamera && flir.selectedCapture && !flir.pickedMissing && (
            <Button disabled={flir.importing} onClick={() => void flir.saveSelectedRaw()}>
              {s.saveRadiometricJpg}
            </Button>
          )}
          {flir.activeCamera?.supports_remote_capture && (
            <Button disabled={flir.triggering} onClick={() => void flir.triggerShutter()}>
              {flir.triggering ? s.triggeringShutter : s.triggerShutter}
            </Button>
          )}
          {onImportCapture && flir.activeCamera && (
            <Button
              variant="primary"
              icon="camera"
              disabled={flir.importing || !flir.activeCamera.is_flir}
              onClick={() => void flir.importSelected()}
            >
              {flir.importing
                ? s.importingCapture
                : (importActionLabel ?? (flir.isPicked ? s.importSelected : s.importLatest))}
            </Button>
          )}
        </>
      }
    >
      <div className={styles.split}>
        <div className={cx(styles.root, styles.splitMedia)}>
          <CameraStage
            stream={stream}
            barExtra={<Button onClick={() => void flir.refreshCamera()}>{s.refreshCamera}</Button>}
          />
        </div>

        <div className={styles.root}>
          <div className={styles.flirBox}>
            <div className={styles.flirHead}>
              <span className={styles.flirTitle}>{s.flirSection}</span>
              <span className={cx(styles.flirStatus, flir.activeCamera?.is_flir && styles.flirOk)}>
                {flir.checking
                  ? s.flirChecking
                  : flir.activeCamera
                    ? s.flirConnected(flir.activeCamera.friendly_name || flir.activeCamera.description || "FLIR")
                    : s.flirDisconnected}
              </span>
            </div>
            {!flir.checking && !flir.activeCamera && (
              <>
                <p className={styles.flirStatus}>{s.usbHelpTitle}</p>
                <ol className={styles.helpList} data-testid="usb-help">
                  <li>{s.usbStepCable}</li>
                  <li>{s.usbStepAwake}</li>
                  <li>{s.usbStepApps}</li>
                  <li>{s.usbStepExplorer}</li>
                </ol>
                {live && <p className={styles.flirStatus}>{s.usbSeparate}</p>}
              </>
            )}
            {flir.activeCamera && !flir.activeCamera.is_flir && (
              <p className={styles.flirStatus} role="alert">
                {s.usbNotFlir(flir.activeCamera.friendly_name || flir.activeCamera.description || "USB")}
              </p>
            )}
            {flir.activeCamera?.is_flir && !flir.listError && flir.captures.length === 0 && (
              <p className={styles.flirStatus}>{s.usbNoCaptures}</p>
            )}
            {flir.activeCamera && flir.listError && (
              <p className={styles.flirStatus} role="alert">
                {s.listFailed(flir.listError)} <Button size="sm" onClick={() => void flir.retryListing()}>{s.retry}</Button>
              </p>
            )}
            {flir.watchError && (
              <p className={styles.flirStatus} role="alert">
                {s.watchFailed(flir.watchError)}{" "}
                <Button size="sm" onClick={() => flir.setAutoImport(true)}>{s.retry}</Button>
              </p>
            )}
            {flir.activeCamera?.is_flir && onImportCapture && !flir.autoImport && flir.captures.length > 0 && (
              <p className={styles.flirStatus}>{s.usbAutoOff}</p>
            )}
            {flir.activeCamera && (
              <div className={styles.flirControls}>
                <div className={styles.captureSelect}>
                  <Field label={s.cameraCaptures}>
                    <Select
                      value={flir.selectedCapture?.object_id ?? ""}
                      onChange={(e) => flir.select(e.target.value)}
                      disabled={flir.captures.length === 0}
                    >
                      {flir.captures.length === 0 && !flir.pickedOutside && <option value="">{s.noCameraCaptures}</option>}
                      {flir.pickedOutside && flir.selectedCapture && (
                        <option value={flir.selectedCapture.object_id}>
                          {flir.pickedMissing
                            ? s.selectedMissing(flir.selectedCapture.file_name)
                            : flir.selectedCapture.file_name}
                        </option>
                      )}
                      {flir.captures.map((c) => (
                        <option key={c.object_id} value={c.object_id}>
                          {`${c.file_name} (${formatSizeKb(c.size_bytes)})`}
                        </option>
                      ))}
                    </Select>
                  </Field>
                </div>
                {onImportCapture && (
                  <Switch
                    checked={flir.autoImport}
                    disabled={!flir.activeCamera.is_flir}
                    label={s.autoImport}
                    onChange={flir.setAutoImport}
                  />
                )}
              </div>
            )}
            {flir.activeCamera && flir.selectedCapture && (
              <p className={styles.flirStatus} role="status">
                {flir.pickedMissing
                  ? s.selectedMissing(flir.selectedCapture.file_name)
                  : (flir.isPicked ? s.selectedFile : s.latestFile)(formatTaken(flir.selectedCapture, locale))}
              </p>
            )}
            {flir.activeCamera && flir.truncated && <p className={styles.flirStatus}>{s.listTruncated}</p>}
          </div>
          <p className={styles.flirStatus}>{flir.activeCamera && flir.autoImport ? s.autoImportHint : s.uvcNote}</p>
        </div>
      </div>
    </Dialog>
  );
}
