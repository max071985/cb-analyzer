import { formatMode, useI18n } from "../i18n";
import type { ProfileRecord } from "../types";

interface Props {
  profiles: ProfileRecord[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onNewProfile: () => void;
  onEditSelected: () => void;
  onExportBundle: () => void;
  onImportBundle: () => void;
}

export function ProfileSidebar({
  profiles,
  selectedId,
  onSelect,
  onNewProfile,
  onEditSelected,
  onExportBundle,
  onImportBundle,
}: Props) {
  const { locale, t } = useI18n();

  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-dot" />
        CB Analyzer
      </div>
      <div style={{ fontSize: 12, color: "var(--muted)" }}>
        {t.subtitle}
      </div>

      <div style={{ display: "flex", gap: 6, flexWrap: "wrap", marginTop: 4 }}>
        <button className="btn btn-primary" onClick={onNewProfile}>
          {t.newProfile}
        </button>
        <button
          className="btn"
          disabled={!selectedId}
          onClick={onEditSelected}
        >
          {t.editZones}
        </button>
      </div>

      <div className="section-label">
        {t.boardProfiles} ({profiles.length})
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1, overflowY: "auto" }}>
        {profiles.length === 0 && (
          <div style={{ fontSize: 12, color: "var(--muted)", lineHeight: 1.5 }}>
            {t.noProfilesHint}
          </div>
        )}
        {profiles.map((rec) => {
          const p = rec.profile;
          const active = p.id === selectedId;
          const fMark = locale === "ru" ? "Л" : "F";
          const bMark = locale === "ru" ? "О" : "B";
          return (
            <div
              key={p.id}
              className={`profile-item ${active ? "selected" : ""}`}
              onClick={() => onSelect(p.id)}
            >
              <div className="profile-name">{p.name}</div>
              <div className="profile-meta">
                <span>
                  {p.revision} · {formatMode(p.alignment_mode, locale)}
                </span>
                <span>
                  {rec.golden_front_file ? `${fMark}✓` : `${fMark}–`}{" "}
                  {rec.golden_back_file ? `${bMark}✓` : `${bMark}–`}
                </span>
              </div>
            </div>
          );
        })}
      </div>

      <div className="section-label">{t.portableBundles}</div>
      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
        <button className="btn" disabled={!selectedId} onClick={onExportBundle}>
          {t.exportBtn}
        </button>
        <button className="btn" onClick={onImportBundle}>
          {t.importBtn}
        </button>
      </div>
    </aside>
  );
}
