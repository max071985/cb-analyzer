import { strings as shellStrings, type ShellStrings } from "../../state/strings";
import type { ImportAsk } from "../../state/session";
import { hiddenSettings, type HiddenSetting } from "../../state/results";
import type { BoardProfile } from "../../types";
import { Button, Dialog } from "../../ui";
import { useStrings } from "../../useStrings";
import styles from "./Notices.module.css";

const LABEL = {
  min_blob_pixels: "settingMinBlob",
  hot_abs_delta_c: "settingHotAbs",
  cold_abs_delta_c: "settingColdAbs",
  max_temp_alarm_c: "settingAlarm",
  spatial_tolerance_px: "settingTolerance",
  emissivity_override: "settingEmissivity",
} as const satisfies Record<HiddenSetting, keyof ShellStrings>;

const title = (p: BoardProfile) => `${p.name} ${p.revision}`.trim();

/** Asks what to do with a board that already exists, or lists settings nobody would otherwise see. */
export function ImportDialog({ ask }: { ask: ImportAsk }) {
  const s = useStrings(shellStrings);
  const { preview, kind } = ask;
  const hidden = hiddenSettings(preview.profile);
  const hiddenList = hidden.length > 0 && (
    <>
      <p>{s.importHiddenBody(title(preview.profile))}</p>
      <ul className={styles.items} data-testid="import-hidden">
        {hidden.map((h) => (
          <li key={h.key}>{s[LABEL[h.key]](h.value)}</li>
        ))}
      </ul>
    </>
  );

  if (kind === "hidden" || !preview.existing) {
    return (
      <Dialog
        title={s.importHiddenTitle}
        size="sm"
        onClose={() => ask.answer(null)}
        footer={
          <Button variant="primary" data-autofocus onClick={() => ask.answer(null)}>
            {s.importHiddenOk}
          </Button>
        }
      >
        <div className={styles.body}>{hiddenList}</div>
      </Dialog>
    );
  }

  const mine = preview.existing;
  const refs = (
    [
      [s.sideFront, !!mine.golden_front_file, preview.has_front],
      [s.sideBack, !!mine.golden_back_file, preview.has_back],
    ] as const
  ).flatMap(([side, have, comes]) =>
    have && comes ? [s.importRefReplaced(side)] : have ? [s.importRefRemoved(side)] : comes ? [s.importRefAdded(side)] : [],
  );

  return (
    <Dialog
      title={s.importExistsTitle}
      size="md"
      onClose={() => ask.answer(null)}
      footer={
        <>
          <Button onClick={() => ask.answer(null)}>{s.importCancel}</Button>
          <Button variant="danger" onClick={() => ask.answer("replace")} data-testid="import-replace">
            {s.importReplace}
          </Button>
          <Button variant="primary" data-autofocus onClick={() => ask.answer("copy")} data-testid="import-copy">
            {s.importCopy}
          </Button>
        </>
      }
    >
      <div className={styles.body} data-testid="import-conflict">
        <p>{s.importExistsBody(title(mine.profile), title(preview.profile))}</p>
        <p>{s.importWillReplace}</p>
        <ul className={styles.items}>
          {[s.importSettings, ...refs].map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
        {hiddenList}
      </div>
    </Dialog>
  );
}
