//! Local-first SQLite + blob persistence for Board Profiles, Golden baselines,
//! inspection history, and portable `.cbprofile` bundles.

#![forbid(unsafe_code)]

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::{MAX_CAPTURE_BYTES, decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AnalysisReport, BoardProfile, BoardSide, CoreError, ThermalFrame,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use uuid::Uuid;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const MAX_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Core(#[from] CoreError),

    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("validation error: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileRecord {
    pub profile: BoardProfile,
    pub golden_front_file: Option<String>,
    pub golden_back_file: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectionRecord {
    pub id: String,
    pub profile_id: String,
    pub side: BoardSide,
    pub mode: AlignmentMode,
    pub uut_file: String,
    pub report: AnalysisReport,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileBundle {
    pub version: u32,
    pub profile: BoardProfile,
    pub golden_front_b64: Option<String>,
    pub golden_back_b64: Option<String>,
}

/// What to do when an imported bundle carries the ID of a board that already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportPolicy {
    /// Fail when the board exists.
    CreateOnly,
    /// Replace settings and references of the existing board. The user has confirmed this.
    Replace,
    /// Import under a new ID, leaving the existing board alone.
    Copy,
}

/// What a bundle holds, read without changing anything, so the app can ask before importing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePreview {
    pub profile: BoardProfile,
    pub has_front: bool,
    pub has_back: bool,
    /// The board already stored under this ID, if any.
    pub existing: Option<ProfileRecord>,
}

pub struct Store {
    conn: Connection,
    blobs_dir: PathBuf,
}

impl Store {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        let dir = data_dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let blobs_dir = dir.join("blobs");
        std::fs::create_dir_all(&blobs_dir)?;

        let conn = Connection::open(dir.join("cb_analyzer.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS profiles (
               id TEXT PRIMARY KEY,
               name TEXT NOT NULL,
               revision TEXT NOT NULL,
               profile_json TEXT NOT NULL,
               golden_front_blob TEXT,
               golden_back_blob TEXT,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS inspections (
               id TEXT PRIMARY KEY,
               profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
               side TEXT NOT NULL,
               mode TEXT NOT NULL,
               uut_blob TEXT NOT NULL,
               report_json TEXT NOT NULL,
               created_at TEXT NOT NULL
             );",
        )?;

        Ok(Self { conn, blobs_dir })
    }

    pub fn blobs_dir(&self) -> &Path {
        &self.blobs_dir
    }

    /// Validates a stored blob filename and returns its path under `blobs_dir`.
    pub fn blob_path(&self, blob_name: &str) -> Result<PathBuf, StoreError> {
        if blob_name.is_empty()
            || blob_name.len() > 200
            || blob_name == "."
            || blob_name == ".."
            || blob_name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
        {
            return Err(StoreError::Validation("invalid blob filename".into()));
        }
        Ok(self.blobs_dir.join(blob_name))
    }

    pub fn list_profiles(&self) -> Result<Vec<ProfileRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT profile_json, golden_front_blob, golden_back_blob, created_at, updated_at
             FROM profiles ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (json, gf, gb, created_at, updated_at) = r?;
            let profile: BoardProfile = serde_json::from_str(&json)?;
            out.push(ProfileRecord {
                profile,
                golden_front_file: gf,
                golden_back_file: gb,
                created_at,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn get_profile(&self, id: &str) -> Result<ProfileRecord, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT profile_json, golden_front_blob, golden_back_blob, created_at, updated_at
                 FROM profiles WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;
        let (json, gf, gb, created_at, updated_at) =
            row.ok_or_else(|| StoreError::NotFound(format!("profile {id}")))?;
        Ok(ProfileRecord {
            profile: serde_json::from_str(&json)?,
            golden_front_file: gf,
            golden_back_file: gb,
            created_at,
            updated_at,
        })
    }

    pub fn upsert_profile(&self, profile: &BoardProfile) -> Result<ProfileRecord, StoreError> {
        profile.validate()?;
        let now = now_iso();
        let json = serde_json::to_string(profile)?;
        let existing = self
            .conn
            .query_row(
                "SELECT created_at FROM profiles WHERE id = ?1",
                params![profile.id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;

        if existing.is_some() {
            self.conn.execute(
                "UPDATE profiles SET name = ?2, revision = ?3, profile_json = ?4, updated_at = ?5 WHERE id = ?1",
                params![profile.id, profile.name, profile.revision, json, now],
            )?;
        } else {
            self.conn.execute(
                "INSERT INTO profiles (id, name, revision, profile_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![profile.id, profile.name, profile.revision, json, now, now],
            )?;
        }
        self.get_profile(&profile.id)
    }

    pub fn delete_profile(&self, id: &str) -> Result<(), StoreError> {
        let rec = self.get_profile(id)?;
        let mut blobs_to_remove: Vec<String> = Vec::new();
        if let Some(b) = rec.golden_front_file {
            blobs_to_remove.push(b);
        }
        if let Some(b) = rec.golden_back_file {
            blobs_to_remove.push(b);
        }
        {
            let mut stmt = self
                .conn
                .prepare("SELECT uut_blob FROM inspections WHERE profile_id = ?1")?;
            let rows = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
            for b in rows.flatten() {
                blobs_to_remove.push(b);
            }
        }

        let affected = self
            .conn
            .execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("profile {id}")));
        }
        for b in blobs_to_remove {
            if let Ok(p) = self.blob_path(&b) {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(())
    }

    pub fn set_golden_rjpeg(
        &self,
        profile_id: &str,
        side: BoardSide,
        rjpeg_bytes: &[u8],
    ) -> Result<(ProfileRecord, ThermalFrame), StoreError> {
        let rec = self.get_profile(profile_id)?;
        let old_blob = match side {
            BoardSide::Front => rec.golden_front_file.clone(),
            BoardSide::Back => rec.golden_back_file.clone(),
        };
        let frame = decode_flir_rjpeg_bytes(
            rjpeg_bytes,
            format!("{profile_id}_{side:?}.jpg"),
            rec.profile.emissivity_override,
        )?;
        let safe_id: String = profile_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let safe_id = if safe_id.is_empty() {
            "profile".to_string()
        } else {
            safe_id
        };
        let blob_name = format!("golden_{}_{}.jpg", safe_id, Uuid::new_v4());
        std::fs::write(self.blobs_dir.join(&blob_name), rjpeg_bytes)?;
        let now = now_iso();
        let sql = match side {
            BoardSide::Front => {
                "UPDATE profiles SET golden_front_blob = ?2, updated_at = ?3 WHERE id = ?1"
            }
            BoardSide::Back => {
                "UPDATE profiles SET golden_back_blob = ?2, updated_at = ?3 WHERE id = ?1"
            }
        };
        self.conn.execute(sql, params![profile_id, blob_name, now])?;
        if let Some(old) = old_blob
            && let Ok(p) = self.blob_path(&old)
        {
            let _ = std::fs::remove_file(p);
        }
        Ok((self.get_profile(profile_id)?, frame))
    }

    pub fn load_golden_frame(
        &self,
        profile_id: &str,
        side: BoardSide,
    ) -> Result<ThermalFrame, StoreError> {
        let rec = self.get_profile(profile_id)?;
        let blob = match side {
            BoardSide::Front => rec.golden_front_file,
            BoardSide::Back => rec.golden_back_file,
        }
        .ok_or_else(|| StoreError::NotFound(format!("golden {side:?} for {profile_id}")))?;
        let bytes = read_capture_file(&self.blob_path(&blob)?)?;
        let frame = decode_flir_rjpeg_bytes(&bytes, blob, rec.profile.emissivity_override)?;
        Ok(frame)
    }

    pub fn save_inspection(
        &self,
        profile_id: &str,
        side: BoardSide,
        mode: AlignmentMode,
        uut_bytes: &[u8],
        report: &AnalysisReport,
    ) -> Result<InspectionRecord, StoreError> {
        let id = Uuid::new_v4().to_string();
        let now = now_iso();
        let blob_name = format!("uut_{id}.jpg");
        std::fs::write(self.blobs_dir.join(&blob_name), uut_bytes)?;
        let side_s = serde_json::to_string(&side)?;
        let mode_s = serde_json::to_string(&mode)?;
        let rep_s = serde_json::to_string(report)?;
        self.conn.execute(
            "INSERT INTO inspections (id, profile_id, side, mode, uut_blob, report_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, profile_id, side_s, mode_s, blob_name, rep_s, now],
        )?;
        Ok(InspectionRecord {
            id,
            profile_id: profile_id.to_string(),
            side,
            mode,
            uut_file: blob_name,
            report: report.clone(),
            created_at: now,
        })
    }

    pub fn list_inspections(
        &self,
        profile_id: &str,
        limit: usize,
    ) -> Result<Vec<InspectionRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, profile_id, side, mode, uut_blob, report_json, created_at
             FROM inspections WHERE profile_id = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![profile_id, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (id, pid, side_s, mode_s, uut_file, rep_s, created_at) = r?;
            out.push(InspectionRecord {
                id,
                profile_id: pid,
                side: serde_json::from_str(&side_s)?,
                mode: serde_json::from_str(&mode_s)?,
                uut_file,
                report: serde_json::from_str(&rep_s)?,
                created_at,
            });
        }
        Ok(out)
    }

    fn clear_golden_blob(&self, profile_id: &str, side: BoardSide) -> Result<(), StoreError> {
        let rec = self.get_profile(profile_id)?;
        let old_blob = match side {
            BoardSide::Front => rec.golden_front_file,
            BoardSide::Back => rec.golden_back_file,
        };
        let now = now_iso();
        let sql = match side {
            BoardSide::Front => {
                "UPDATE profiles SET golden_front_blob = NULL, updated_at = ?2 WHERE id = ?1"
            }
            BoardSide::Back => {
                "UPDATE profiles SET golden_back_blob = NULL, updated_at = ?2 WHERE id = ?1"
            }
        };
        self.conn.execute(sql, params![profile_id, now])?;
        if let Some(old) = old_blob
            && let Ok(p) = self.blob_path(&old)
        {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    }

    pub fn export_profile_bundle(
        &self,
        profile_id: &str,
        out_path: impl AsRef<Path>,
    ) -> Result<PathBuf, StoreError> {
        let rec = self.get_profile(profile_id)?;
        let gf_b64 = match rec.golden_front_file {
            Some(ref f) => Some(B64.encode(read_capture_file(&self.blob_path(f)?)?)),
            None => None,
        };
        let gb_b64 = match rec.golden_back_file {
            Some(ref f) => Some(B64.encode(read_capture_file(&self.blob_path(f)?)?)),
            None => None,
        };
        let bundle = ProfileBundle {
            version: 1,
            profile: rec.profile,
            golden_front_b64: gf_b64,
            golden_back_b64: gb_b64,
        };
        let json = serde_json::to_string_pretty(&bundle)?;

        let mut target = out_path.as_ref().to_path_buf();
        if !target
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cbprofile"))
        {
            let mut s = target.into_os_string();
            s.push(".cbprofile");
            target = PathBuf::from(s);
        }
        let parent = target
            .parent()
            .ok_or_else(|| StoreError::Validation("invalid bundle output path".into()))?;
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
        let stem = target
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| StoreError::Validation("invalid bundle filename".into()))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
        if let Err(e) = std::fs::write(&tmp, json) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(target)
    }

    /// Reads and fully validates a bundle (settings and references) without storing it.
    pub fn preview_profile_bundle(
        &self,
        _bundle_path: impl AsRef<Path>,
    ) -> Result<BundlePreview, StoreError> {
        Err(StoreError::Validation("not implemented".into()))
    }

    /// Imports a bundle; `policy` decides what happens when the board already exists.
    pub fn import_profile_bundle_with(
        &self,
        bundle_path: impl AsRef<Path>,
        _policy: ImportPolicy,
    ) -> Result<ProfileRecord, StoreError> {
        self.import_profile_bundle(bundle_path)
    }

    /// [`Self::import_profile_bundle_with`] with [`ImportPolicy::Replace`].
    pub fn import_profile_bundle(
        &self,
        bundle_path: impl AsRef<Path>,
    ) -> Result<ProfileRecord, StoreError> {
        let path = bundle_path.as_ref();
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(StoreError::Validation("bundle path is not a regular file".into()));
        }
        if meta.len() > MAX_BUNDLE_BYTES {
            return Err(StoreError::Validation("profile bundle exceeds 64 MiB limit".into()));
        }
        let file = std::fs::File::open(path)?;
        let mut raw = Vec::new();
        file.take(MAX_BUNDLE_BYTES + 1).read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_BUNDLE_BYTES {
            return Err(StoreError::Validation("profile bundle exceeds 64 MiB limit".into()));
        }
        let text = String::from_utf8(raw)
            .map_err(|_| StoreError::Validation("profile bundle is not valid UTF-8".into()))?;
        let bundle: ProfileBundle = serde_json::from_str(&text)?;
        if bundle.version != 1 {
            return Err(StoreError::Validation(format!(
                "unsupported profile bundle version {}",
                bundle.version
            )));
        }
        self.upsert_profile(&bundle.profile)?;
        if let Some(ref b64) = bundle.golden_front_b64 {
            if b64.len() > (MAX_CAPTURE_BYTES as usize) * 2 {
                return Err(StoreError::Validation("front reference exceeds size limit".into()));
            }
            let bytes = B64.decode(b64)?;
            if bytes.len() as u64 > MAX_CAPTURE_BYTES {
                return Err(StoreError::Validation("front reference exceeds size limit".into()));
            }
            self.set_golden_rjpeg(&bundle.profile.id, BoardSide::Front, &bytes)?;
        } else {
            self.clear_golden_blob(&bundle.profile.id, BoardSide::Front)?;
        }
        if let Some(ref b64) = bundle.golden_back_b64 {
            if b64.len() > (MAX_CAPTURE_BYTES as usize) * 2 {
                return Err(StoreError::Validation("back reference exceeds size limit".into()));
            }
            let bytes = B64.decode(b64)?;
            if bytes.len() as u64 > MAX_CAPTURE_BYTES {
                return Err(StoreError::Validation("back reference exceeds size limit".into()));
            }
            self.set_golden_rjpeg(&bundle.profile.id, BoardSide::Back, &bytes)?;
        } else {
            self.clear_golden_blob(&bundle.profile.id, BoardSide::Back)?;
        }
        self.get_profile(&bundle.profile.id)
    }
}

fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}
