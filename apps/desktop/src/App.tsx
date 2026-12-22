import { useEffect, useRef, useState } from "react";
import { CameraWatchChip } from "./state/cameraWatch";
import { hasReference, resultKey } from "./state/session";
import { SessionProvider, useSessionState, useStore } from "./state/SessionProvider";
import { strings } from "./state/strings";
import { UpdateChip } from "./state/UpdateChip";
import { UpdateOutcome } from "./state/UpdateOutcome";
import { Button, IconButton, Icon, Segmented } from "./ui";
import { useStrings } from "./useStrings";
import type { BoardSide } from "./types";
import { BoardEditor } from "./views/boards/BoardEditor";
import { BoardPicker } from "./views/boards/BoardPicker";
import { DropOverlay } from "./views/inspect/DropOverlay";
import { FailureNotice } from "./views/inspect/FailureNotice";
import { ImportDialog } from "./views/inspect/ImportDialog";
import { InspectScreen } from "./views/inspect/InspectScreen";
import { LiveView } from "./views/live/LiveView";
import { SettingsDialog } from "./views/settings/SettingsDialog";
import styles from "./App.module.css";

export function App() {
  return (
    <SessionProvider>
      <Shell />
    </SessionProvider>
  );
}

function Shell() {
  const store = useStore();
  const st = useSessionState();
  const s = useStrings(strings);
  const [editor, setEditor] = useState<{ id: string | null } | null>(null);
  const [settings, setSettings] = useState<false | "top" | "updates">(false);

  const rec = st.boards.find((b) => b.profile.id === st.boardId) ?? null;
  const aimAvailable = hasReference(rec, st.side);
  const live = st.live && aimAvailable && !!rec;
  const key = rec ? resultKey(rec.profile.id, st.side) : "";
  /** Already on the start screen: nothing on screen to leave. */
  const atHome = !live && !(key && (st.results[key] || st.errors[key]));

  // Ctrl+, opens settings (one listener, latest state through the ref)
  const latest = useRef<(e: KeyboardEvent) => void>(() => {});
  latest.current = (e) => {
    if (e.code !== "Comma" || !(e.ctrlKey || e.metaKey) || e.altKey || e.defaultPrevented) return;
    if (document.querySelector("dialog[open]")) return;
    e.preventDefault();
    setSettings("top");
  };
  useEffect(() => {
    const f = (e: KeyboardEvent) => latest.current(e);
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, []);

  return (
    <div className={styles.app}>
      <header className={styles.top}>
        <IconButton
          icon="home"
          label={s.home}
          disabled={atHome}
          onClick={store.goHome}
          data-testid="home"
        />
        <BoardPicker
          boards={st.boards}
          current={rec}
          onSelect={store.selectBoard}
          onNew={() => setEditor({ id: null })}
          onEdit={(id) => setEditor({ id })}
          onImport={() => void store.importBoard()}
          onExport={(id) => void store.exportBoard(id)}
        />
        {rec && (
          <Segmented<BoardSide>
            label={s.side}
            value={st.side}
            onChange={store.setSide}
            options={[
              { value: "front", label: s.front },
              { value: "back", label: s.back },
            ]}
          />
        )}
        <span className={styles.spacer} />
        <UpdateChip onOpen={() => setSettings("updates")} />
        <Chips />
        {rec && aimAvailable && (
          <Button
            variant="ghost"
            icon="target"
            className={styles.aim}
            aria-pressed={live}
            title={live ? s.aimExit : s.aimTitle}
            onClick={() => store.setLive(!live)}
          >
            {s.aim}
          </Button>
        )}
        <IconButton icon="gear" label={s.settings} onClick={() => setSettings("top")} />
      </header>

      <FailureNotice />

      <main className={styles.main}>
        {live && rec ? (
          <LiveView
            record={rec}
            side={st.side}
            mode={st.mode}
            onModeChange={store.setMode}
            onImportCapture={(path, target) => store.inspectPath(path, { target })}
            onExit={() => store.setLive(false)}
          />
        ) : (
          <InspectScreen onNewBoard={() => setEditor({ id: null })} />
        )}
      </main>

      {editor && (
        <BoardEditor
          record={editor.id ? (st.boards.find((b) => b.profile.id === editor.id) ?? null) : null}
          initialSide={st.side}
          watchDir={st.watchDir}
          onChooseWatch={() => void store.chooseWatch()}
          onStopWatch={() => void store.stopWatch()}
          onClose={() => setEditor(null)}
          onSaved={(r) => {
            store.boardSaved(r);
            setEditor((e) => (e && e.id === null ? { id: r.profile.id } : e));
          }}
          onReferenceChanged={store.referenceChanged}
          onDeleted={(id) => {
            store.boardDeleted(id);
            setEditor(null);
          }}
        />
      )}
      {st.importAsk && <ImportDialog ask={st.importAsk} />}
      {settings && <SettingsDialog showUpdates={settings === "updates"} onClose={() => setSettings(false)} />}
      <UpdateOutcome />
      <DropOverlay st={st} />
    </div>
  );
}

function folderName(p: string) {
  const parts = p.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] ?? p;
}

function Chips() {
  const store = useStore();
  const st = useSessionState();
  const s = useStrings(strings);
  const [now, setNow] = useState(() => Date.now());

  // Deadline based: the clock only decides when to look, never what the time is.
  const warm = st.warm;
  useEffect(() => {
    if (!warm) return;
    const tick = () => {
      setNow(Date.now());
      store.checkWarm();
    };
    tick();
    const t = setInterval(tick, 250);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(t);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [warm, store]);

  const left = warm ? Math.max(0, Math.ceil((warm.deadline - now) / 1000)) : 0;
  const clock = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;

  return (
    <>
      <CameraWatchChip />
      {st.watchDir && (
        <button type="button" className={styles.chip} title={`${s.watchingTitle}\n${st.watchDir}`} onClick={() => void store.stopWatch()} data-testid="chip-watch">
          <span className={styles.chipText}>{s.watching(folderName(st.watchDir))}</span>
          <Icon name="close" size={14} />
        </button>
      )}
      {warm && (
        <button type="button" className={styles.chip} title={s.warmUpTitle} onClick={store.cancelWarm} data-testid="chip-warm">
          <span className={styles.chipText}>{s.warmUp(clock)}</span>
          <Icon name="close" size={14} />
        </button>
      )}
    </>
  );
}

export default App;
