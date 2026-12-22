import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { formatReason, useI18n } from "../../i18n";
import { cameraWatch } from "../../state/cameraWatch";
import { useStore } from "../../state/SessionProvider";
import type { UpdateProgress } from "../../types";
import { Button, Dialog } from "../../ui";
import { useStrings } from "../../useStrings";
import styles from "./SettingsDialog.module.css";
import { strings } from "./strings";

type Step = "download" | "finish" | "restart" | { error: string };

/** What the backend answers when the user cancels a download. */
const CANCELLED = "cancelled";

/** Downloads a version, then closes the app so that it can be replaced and started again. While
 *  this is open nothing else can be changed, so no work can be lost by the restart. */
export function UpdateDialog({ version, onClose }: { version: string; onClose(): void }) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const store = useStore();
  const [step, setStep] = useState<Step>("download");
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const started = useRef(false);

  useEffect(() => {
    const off = listen<UpdateProgress>("update-progress", (e) => setProgress(e.payload));
    return () => void off.then((f) => f()).catch(() => {});
  }, []);

  const run = async () => {
    setProgress(null);
    setStep("download");
    try {
      await api.downloadUpdate(version);
    } catch (e) {
      if (String(e) === CANCELLED) onClose();
      else setStep({ error: String(e) });
      return;
    }
    setStep("finish");
    const camera = cameraWatch.keptDevice();
    const watching = cameraWatch.getState().status !== "off";
    if (watching) cameraWatch.setEnabled(false);
    await cameraWatch.idle();
    const session = await store.suspend();
    setStep("restart");
    try {
      await api.applyUpdate({ session, camera });
    } catch (e) {
      // Nothing was changed: go on where the user was.
      if (watching) cameraWatch.setEnabled(true);
      if (session.watchDir) void store.startWatch(session.watchDir);
      setStep({ error: String(e) });
    }
  };

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    void run();
  }, []);

  if (typeof step === "object") {
    return (
      <Dialog
        title={s.updateFailedTitle(version)}
        size="sm"
        onClose={onClose}
        footer={
          <>
            <Button data-autofocus onClick={onClose}>{s.updateClose}</Button>
            <Button variant="primary" onClick={() => void run()}>{s.updateRetry}</Button>
          </>
        }
      >
        <p className={styles.updateStep} role="alert">{formatReason(step.error, locale)}</p>
        <p className={styles.updateStep}>{s.updateNothingChanged}</p>
      </Dialog>
    );
  }

  const mb = (n: number) => (n / 1e6).toLocaleString(locale, { maximumFractionDigits: 1, minimumFractionDigits: 1 });
  const text = {
    download: progress ? s.updateDownloaded(mb(progress.received), mb(progress.total)) : s.updateConnecting,
    finish: s.updateFinishing,
    restart: s.updateRestarting,
  }[step];
  return (
    <Dialog
      title={s.updateInstalling(version)}
      size="sm"
      dismissable={false}
      onClose={() => {}}
      footer={<Button disabled={step !== "download"} onClick={() => void api.cancelUpdate()}>{s.updateCancel}</Button>}
    >
      <progress
        className={styles.updateProgress}
        aria-label={s.updateInstalling(version)}
        {...(step === "download" && progress ? { value: progress.received, max: progress.total } : {})}
      />
      <p className={styles.updateStep} role={step === "download" ? undefined : "status"}>{text}</p>
      <p className={styles.updateMeta}>{s.updateKeeps}</p>
    </Dialog>
  );
}
