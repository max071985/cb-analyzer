import { useEffect, useState } from "react";
import { api } from "../api";
import { formatReason, useI18n } from "../i18n";
import type { UpdateReport } from "../types";
import { Button, Dialog, useToast } from "../ui";
import { useStrings } from "../useStrings";
import { cameraWatch } from "./cameraWatch";
import { useSessionState, useStore } from "./SessionProvider";
import { strings } from "./strings";

/** The backend tells each report once, so it is asked for once per start. */
let asked = false;

/** After an update: reopens what was open, and says whether it worked. */
export function UpdateOutcome() {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const store = useStore();
  const { loaded } = useSessionState();
  const toast = useToast();
  const [problem, setProblem] = useState<UpdateReport | null>(null);

  useEffect(() => {
    if (!loaded || asked) return;
    asked = true;
    void api
      .takeUpdateReport()
      .then((report) => {
        if (!report) return;
        if (!report.installed || report.data_missing) setProblem(report);
        else toast.show({ tone: "ok", message: s.updated(report.version) });
        const before = report.resume as { session?: unknown; camera?: unknown } | null;
        store.resume(before?.session);
        if (typeof before?.camera === "string") cameraWatch.resume(before.camera);
      })
      .catch(() => {});
  }, [loaded]);

  if (!problem) return null;
  const close = () => setProblem(null);
  return (
    <Dialog
      title={problem.installed ? s.dataMissingTitle : s.updateFailedTitle(problem.version)}
      size="sm"
      onClose={close}
      footer={<Button variant="primary" data-autofocus onClick={close}>{s.ok}</Button>}
    >
      {!problem.installed && <p>{formatReason(problem.error ?? "", locale)}</p>}
      <p style={{ marginTop: "var(--s2)" }}>{problem.data_missing ? s.dataMissing(problem.backup) : s.updateFailed(problem.from_version)}</p>
    </Dialog>
  );
}
