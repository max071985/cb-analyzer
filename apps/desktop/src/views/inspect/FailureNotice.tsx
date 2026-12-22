import { useI18n } from "../../i18n";
import { fileName } from "../../state/results";
import { resultKey } from "../../state/session";
import { useSessionState, useStore } from "../../state/SessionProvider";
import { strings as shellStrings } from "../../state/strings";
import { Button, Icon } from "../../ui";
import { useStrings } from "../../useStrings";
import { captureGuide } from "./guide";
import styles from "./Notices.module.css";

/** Captures of this board and side that failed while others went through. */
export function FailureNotice() {
  const store = useStore();
  const st = useSessionState();
  const s = useStrings(shellStrings);
  const { locale } = useI18n();
  const id = st.boardId;
  if (!id) return null;
  const key = resultKey(id, st.side);
  // the one the error screen is already showing is not repeated
  const shownByScreen = st.pending[key] ? undefined : st.errors[key]?.path;
  const list = (st.failures[key] ?? []).filter((f) => f.path !== shownByScreen);
  if (!list.length) return null;
  return (
    <section className={styles.failures} role="alert" data-testid="failed-captures">
      <Icon name="warning" size={16} />
      <div className={styles.failBody}>
        <p className={styles.failTitle}>{s.failedTitle(list.length)}</p>
        <ul className={styles.failList}>
          {list.map((f) => (
            <li key={f.id}>
              <span className={styles.file} title={f.path}>
                {fileName(f.path)}
              </span>
              <span className={styles.reason} title={f.message}>
                {captureGuide(f.message, locale, { mode: f.mode, hasPath: true }).title || f.message}
              </span>
              <Button size="sm" onClick={() => store.retryFailure(id, st.side, f.id)}>
                {s.failedRetry}
              </Button>
            </li>
          ))}
        </ul>
      </div>
      <Button size="sm" variant="ghost" onClick={() => store.dismissFailures(id, st.side)}>
        {s.failedDismiss}
      </Button>
    </section>
  );
}
