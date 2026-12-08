import { hasReference, type SessionState } from "../../state/session";
import { useStrings } from "../../useStrings";
import { strings } from "./strings";
import styles from "./DropOverlay.module.css";

/** Full-window state while files are dragged over: says exactly what dropping will do. */
export function DropOverlay({ st }: { st: SessionState }) {
  const s = useStrings(strings);
  if (!st.drag) return null;
  const rec = st.boards.find((b) => b.profile.id === st.boardId) ?? null;
  const { kind, count } = st.drag;
  let text: string;
  if (kind === "capture" || kind === "reference") {
    text = !rec ? s.noBoardsTitle : !hasReference(rec, st.side) ? s.dropReference(st.side) : s.dropInspect(st.side, count);
  } else if (kind === "board") text = s.dropBoard;
  else if (kind === "theme") text = s.dropTheme;
  else text = s.dropUnsupported;
  return (
    <div className={styles.overlay} data-testid="drop-overlay" data-kind={kind} role="status">
      <div className={styles.target}>
        <p>{text}</p>
      </div>
    </div>
  );
}
