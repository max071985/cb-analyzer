import { useEffect, useState } from "react";
import { api } from "./api";
import { InspectionView } from "./components/InspectionView";
import { LiveCoachView } from "./components/LiveCoachView";
import { ProfileEditorModal } from "./components/ProfileEditorModal";
import { ProfileSidebar } from "./components/ProfileSidebar";
import { useI18n } from "./i18n";
import type { AlignmentMode, BoardSide, ProfileRecord } from "./types";

type AppTab = "inspect" | "live";

export function App() {
  const { locale, setLocale, t } = useI18n();
  const [profiles, setProfiles] = useState<ProfileRecord[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [side, setSide] = useState<BoardSide>("front");
  const [mode, setMode] = useState<AlignmentMode>("handheld");
  const [activeTab, setActiveTab] = useState<AppTab>("inspect");
  const [editorState, setEditorState] = useState<{ open: boolean; isNew: boolean }>({
    open: false,
    isNew: false,
  });
  const [banner, setBanner] = useState<string>("");

  const refreshProfiles = async (preferId?: string) => {
    const list = await api.listProfiles();
    setProfiles(list);
    if (preferId && list.some((p) => p.profile.id === preferId)) {
      setSelectedId(preferId);
    } else if (!selectedId && list.length > 0) {
      setSelectedId(list[0].profile.id);
      setMode(list[0].profile.alignment_mode);
    }
  };

  useEffect(() => {
    refreshProfiles().catch((e) => setBanner(`${t.initError} ${String(e)}`));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const selected = profiles.find((p) => p.profile.id === selectedId) ?? null;

  const handleSelect = (id: string) => {
    setSelectedId(id);
    const rec = profiles.find((p) => p.profile.id === id);
    if (rec) setMode(rec.profile.alignment_mode);
  };

  const handleExport = async () => {
    if (!selected) return;
    const path = await api.pickSaveBundle(selected.profile.id, t.dialogExportTitle);
    if (!path) return;
    await api.exportProfileBundle(selected.profile.id, path);
    setBanner(`${t.exportedBundle} ${path}`);
  };

  const handleImport = async () => {
    const path = await api.pickOpenBundle(t.dialogImportTitle);
    if (!path) return;
    const rec = await api.importProfileBundle(path);
    await refreshProfiles(rec.profile.id);
    setBanner(`${t.importedProfile} ${rec.profile.name}`);
  };

  return (
    <div className="app-shell">
      <ProfileSidebar
        profiles={profiles}
        selectedId={selectedId}
        onSelect={handleSelect}
        onNewProfile={() => setEditorState({ open: true, isNew: true })}
        onEditSelected={() => setEditorState({ open: true, isNew: false })}
        onExportBundle={handleExport}
        onImportBundle={handleImport}
      />

      <main className="main-area">
        <header className="topbar">
          <div>
            <b style={{ fontSize: 15 }}>
              {selected ? `${selected.profile.name} (${selected.profile.revision})` : t.noProfileSelected}
            </b>
          </div>
          <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
            <button
              className={`btn ${activeTab === "inspect" ? "btn-active" : ""}`}
              onClick={() => setActiveTab("inspect")}
            >
              {t.tabInspect}
            </button>
            <button
              className={`btn ${activeTab === "live" ? "btn-active" : ""}`}
              onClick={() => setActiveTab("live")}
            >
              {t.tabLive}
            </button>
            <div style={{ display: "inline-flex", border: "1px solid var(--border)", borderRadius: 6, overflow: "hidden", marginLeft: 8 }}>
              <button
                className={`btn ${locale === "en" ? "btn-active" : ""}`}
                style={{ border: "none", borderRadius: 0 }}
                onClick={() => setLocale("en")}
              >
                EN
              </button>
              <button
                className={`btn ${locale === "ru" ? "btn-active" : ""}`}
                style={{ border: "none", borderRadius: 0 }}
                onClick={() => setLocale("ru")}
              >
                RU
              </button>
            </div>
          </div>
        </header>

        <div className="workspace">
          {banner && <div className="banner-info">{banner}</div>}

          {!selected ? (
            <div className="card" style={{ padding: 28, textAlign: "center", color: "var(--muted)" }}>
              {t.emptyWorkspace}
            </div>
          ) : activeTab === "inspect" ? (
            <InspectionView
              record={selected}
              side={side}
              mode={mode}
              onSideChange={setSide}
              onModeChange={setMode}
            />
          ) : (
            <LiveCoachView
              record={selected}
              side={side}
              mode={mode}
              onModeChange={setMode}
            />
          )}
        </div>
      </main>

      {editorState.open && (
        <ProfileEditorModal
          record={editorState.isNew ? null : selected}
          isNew={editorState.isNew}
          onClose={() => setEditorState({ open: false, isNew: false })}
          onSaved={async (rec) => {
            await refreshProfiles(rec.profile.id);
          }}
          onDeleted={async () => {
            setEditorState({ open: false, isNew: false });
            setSelectedId(null);
            await refreshProfiles();
          }}
        />
      )}
    </div>
  );
}
export default App;
