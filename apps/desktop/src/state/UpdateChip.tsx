import { useEffect, useSyncExternalStore } from "react";
import styles from "../App.module.css";
import { api } from "../api";
import { Icon } from "../ui";
import { useStrings } from "../useStrings";
import { strings } from "./strings";
import { UpdateStore, versionToAnnounce } from "./updates";

export const updates = new UpdateStore(() => api.checkForUpdates());

export const useUpdates = () => useSyncExternalStore(updates.subscribe, updates.getState);

/** Looks for a newer version when the app starts, and stays in the top bar until opened or closed. */
export function UpdateChip({ onOpen }: { onOpen(): void }) {
  const s = useStrings(strings);
  const version = versionToAnnounce(useUpdates());
  useEffect(() => void updates.launch(), []);
  if (!version) return null;
  return (
    <span className={styles.chipPair} role="status" data-testid="chip-update">
      <button type="button" className={styles.chipMain} title={s.updateTitle} onClick={onOpen}>
        <span className={styles.chipText}>{s.updateReady(version)}</span>
      </button>
      <button type="button" className={styles.chipClose} aria-label={s.updateHide(version)} title={s.updateHide(version)} onClick={() => updates.hide(version)}>
        <Icon name="close" size={14} />
      </button>
    </span>
  );
}
