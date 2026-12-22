//! Local-first SQLite + blob persistence for Board Profiles, Golden baselines,
//! inspection history, and portable `.cbprofile` bundles.

#![forbid(unsafe_code)]

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::{MAX_CAPTURE_BYTES, decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AnalysisReport, BoardProfile, BoardSide, CoreError, ThermalFrame,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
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

    /// How many boards and inspections are stored, whether or not they can be read.
    pub fn counts(&self) -> Result<(i64, i64), StoreError> {
        Ok(self.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM profiles), (SELECT COUNT(*) FROM inspections)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Writes a complete copy of the database and its capture files into `dir`, which must not
    /// hold one yet. The database is copied through SQLite: recent changes are often only in the
    /// write-ahead log, so copying the file alone would lose them.
    pub fn backup_to(&self, dir: &Path) -> Result<(), StoreError> {
        std::fs::create_dir_all(dir)?;
        let db = dir.join("cb_analyzer.db");
        let target = db
            .to_str()
            .ok_or_else(|| StoreError::Validation("the backup folder's name cannot be used".into()))?;
        self.conn.execute("VACUUM INTO ?1", params![target])?;
        // Capture files are only ever replaced as a whole, so a hard link is a true copy.
        copy_tree(&self.blobs_dir, &dir.join("blobs"), true)?;
        // Best effort: leaves everything in the main file for whoever opens it next.
        let _ = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(())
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

    /// Boards that can be read, newest first. Rows that cannot be decoded are left in place
    /// and reported by [`Self::unreadable_profiles`], so one bad row does not hide the rest.
    pub fn list_profiles(&self) -> Result<Vec<ProfileRecord>, StoreError> {
        Ok(self.scan_profiles()?.0)
    }

    /// IDs of the stored boards that [`Self::list_profiles`] has to leave out.
    pub fn unreadable_profiles(&self) -> Result<Vec<String>, StoreError> {
        Ok(self.scan_profiles()?.1)
    }

    fn scan_profiles(&self) -> Result<(Vec<ProfileRecord>, Vec<String>), StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT profile_json, golden_front_blob, golden_back_blob, created_at, updated_at,
                    id, rowid
             FROM profiles ORDER BY updated_at DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        let mut unreadable = Vec::new();
        while let Some(row) = rows.next()? {
            match profile_from_row(row) {
                Ok(rec) => out.push(rec),
                Err(_) => unreadable.push(row_label(row, 5, 6)?),
            }
        }
        Ok((out, unreadable))
    }

    pub fn get_profile(&self, id: &str) -> Result<ProfileRecord, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT profile_json, golden_front_blob, golden_back_blob, created_at, updated_at
             FROM profiles WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        let row = rows
            .next()?
            .ok_or_else(|| StoreError::NotFound(format!("profile {id}")))?;
        profile_from_row(row)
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

    /// Deletes a board, its references and its history. The stored settings are not decoded,
    /// so a board that cannot be read can still be removed.
    pub fn delete_profile(&self, id: &str) -> Result<(), StoreError> {
        let tx = self.begin()?;
        let mut blobs_to_remove: Vec<String> = tx
            .query_row(
                "SELECT golden_front_blob, golden_back_blob FROM profiles WHERE id = ?1",
                params![id],
                |row| Ok([row.get(0).ok().flatten(), row.get(1).ok().flatten()]),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("profile {id}")))?
            .into_iter()
            .flatten()
            .collect();
        {
            let mut stmt = tx.prepare("SELECT uut_blob FROM inspections WHERE profile_id = ?1")?;
            let rows = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
            for b in rows.flatten() {
                blobs_to_remove.push(b);
            }
        }
        tx.execute("DELETE FROM profiles WHERE id = ?1", params![id])?;
        tx.commit()?;
        for b in blobs_to_remove {
            self.remove_blob(&b);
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
        let blob_name = golden_blob_name(profile_id);
        self.write_blob(&blob_name, rjpeg_bytes)?;
        let now = now_iso();
        let sql = match side {
            BoardSide::Front => {
                "UPDATE profiles SET golden_front_blob = ?2, updated_at = ?3 WHERE id = ?1"
            }
            BoardSide::Back => {
                "UPDATE profiles SET golden_back_blob = ?2, updated_at = ?3 WHERE id = ?1"
            }
        };
        match self.conn.execute(sql, params![profile_id, blob_name, now]) {
            Ok(0) => {
                self.remove_blob(&blob_name);
                return Err(StoreError::NotFound(format!("profile {profile_id}")));
            }
            Ok(_) => {}
            Err(e) => {
                self.remove_blob(&blob_name);
                return Err(e.into());
            }
        }
        if let Some(old) = old_blob {
            self.remove_blob(&old);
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
        let side_s = serde_json::to_string(&side)?;
        let mode_s = serde_json::to_string(&mode)?;
        let rep_s = serde_json::to_string(report)?;
        self.write_blob(&blob_name, uut_bytes)?;
        if let Err(e) = self.conn.execute(
            "INSERT INTO inspections (id, profile_id, side, mode, uut_blob, report_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, profile_id, side_s, mode_s, blob_name, rep_s, now],
        ) {
            self.remove_blob(&blob_name);
            return Err(e.into());
        }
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

    /// The newest `limit` records that can be read. Rows that cannot be decoded are left in
    /// place and reported by [`Self::unreadable_inspections`].
    pub fn list_inspections(
        &self,
        profile_id: &str,
        limit: usize,
    ) -> Result<Vec<InspectionRecord>, StoreError> {
        Ok(self.scan_inspections(profile_id, limit)?.0)
    }

    /// IDs of all of a board's history rows that cannot be read.
    pub fn unreadable_inspections(&self, profile_id: &str) -> Result<Vec<String>, StoreError> {
        Ok(self.scan_inspections(profile_id, usize::MAX)?.1)
    }

    fn scan_inspections(
        &self,
        profile_id: &str,
        limit: usize,
    ) -> Result<(Vec<InspectionRecord>, Vec<String>), StoreError> {
        // `rowid` orders captures saved within the same second.
        let mut stmt = self.conn.prepare(
            "SELECT id, profile_id, side, mode, uut_blob, report_json, created_at, rowid
             FROM inspections WHERE profile_id = ?1 ORDER BY created_at DESC, rowid DESC",
        )?;
        let mut rows = stmt.query(params![profile_id])?;
        let mut out = Vec::new();
        let mut unreadable = Vec::new();
        // The limit counts readable rows, so it cannot be applied in SQL.
        while out.len() < limit {
            let Some(row) = rows.next()? else { break };
            match inspection_from_row(row) {
                Ok(rec) => out.push(rec),
                Err(_) => unreadable.push(row_label(row, 0, 7)?),
            }
        }
        Ok((out, unreadable))
    }

    /// Deletes one history record and its capture.
    pub fn delete_inspection(&self, id: &str) -> Result<(), StoreError> {
        let tx = self.begin()?;
        let blob = delete_inspection_row(&tx, id)?;
        tx.commit()?;
        if let Some(blob) = blob {
            self.remove_blob(&blob);
        }
        Ok(())
    }

    /// Keeps a board's newest `keep` readable records and deletes the older ones with their
    /// captures, returning how many went. Unreadable rows are neither counted nor deleted.
    pub fn prune_inspections(&self, profile_id: &str, keep: usize) -> Result<usize, StoreError> {
        let tx = self.begin()?;
        let old = self.list_inspections(profile_id, usize::MAX)?;
        let mut blobs = Vec::new();
        for rec in old.iter().skip(keep) {
            blobs.extend(delete_inspection_row(&tx, &rec.id)?);
        }
        tx.commit()?;
        for b in &blobs {
            self.remove_blob(b);
        }
        Ok(blobs.len())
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
        bundle_path: impl AsRef<Path>,
    ) -> Result<BundlePreview, StoreError> {
        let bundle = read_bundle(bundle_path.as_ref())?;
        Ok(BundlePreview {
            existing: self.existing_for_preview(&bundle.profile.id)?,
            has_front: bundle.front.is_some(),
            has_back: bundle.back.is_some(),
            profile: bundle.profile,
        })
    }

    /// The stored board under `id`, even if its settings can no longer be decoded: reporting
    /// it as absent would let an import replace it without asking.
    fn existing_for_preview(&self, id: &str) -> Result<Option<ProfileRecord>, StoreError> {
        match self.get_profile(id) {
            Ok(rec) => Ok(Some(rec)),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(_) => Ok(self
                .conn
                .query_row(
                    "SELECT name, revision FROM profiles WHERE id = ?1",
                    params![id],
                    |row| {
                        Ok(ProfileRecord {
                            profile: BoardProfile {
                                id: id.to_string(),
                                name: row.get(0).unwrap_or_default(),
                                revision: row.get(1).unwrap_or_default(),
                                ..BoardProfile::default()
                            },
                            golden_front_file: None,
                            golden_back_file: None,
                            created_at: String::new(),
                            updated_at: String::new(),
                        })
                    },
                )
                .optional()?),
        }
    }

    /// Imports a bundle; `policy` decides what happens when the board already exists.
    /// On any failure the database and the stored references stay as they were.
    pub fn import_profile_bundle_with(
        &self,
        bundle_path: impl AsRef<Path>,
        policy: ImportPolicy,
    ) -> Result<ProfileRecord, StoreError> {
        let mut bundle = read_bundle(bundle_path.as_ref())?;
        let mut written = Vec::new();
        match self.store_bundle(&mut bundle, policy, &mut written) {
            Ok(replaced) => {
                for b in replaced {
                    self.remove_blob(&b);
                }
                self.get_profile(&bundle.profile.id)
            }
            Err(e) => {
                for b in written {
                    self.remove_blob(&b);
                }
                Err(e)
            }
        }
    }

    /// Stores a validated bundle in one transaction. Blobs it creates are pushed to `written`
    /// for the caller to remove on failure; the returned ones are safe to remove.
    fn store_bundle(
        &self,
        bundle: &mut Bundle,
        policy: ImportPolicy,
        written: &mut Vec<String>,
    ) -> Result<Vec<String>, StoreError> {
        let tx = self.begin()?;
        if policy == ImportPolicy::Copy {
            bundle.profile.id = format!("board-{}", Uuid::new_v4());
            bundle.profile.name = free_name(&tx, &bundle.profile.name)?;
        }
        let id = &bundle.profile.id;
        let existing: Option<[Option<String>; 2]> = tx
            .query_row(
                "SELECT golden_front_blob, golden_back_blob FROM profiles WHERE id = ?1",
                params![id],
                |row| Ok([row.get(0).ok().flatten(), row.get(1).ok().flatten()]),
            )
            .optional()?;
        if existing.is_some() && policy == ImportPolicy::CreateOnly {
            return Err(StoreError::Validation(format!(
                "a board with ID {id} already exists"
            )));
        }

        let mut blobs = [None, None];
        for (slot, bytes) in blobs.iter_mut().zip([&bundle.front, &bundle.back]) {
            if let Some(bytes) = bytes {
                let name = golden_blob_name(id);
                self.write_blob(&name, bytes)?;
                written.push(name.clone());
                *slot = Some(name);
            }
        }
        let [front, back] = blobs;

        // An UPDATE, not INSERT OR REPLACE, which would cascade away the board's history.
        let sql = if existing.is_some() {
            "UPDATE profiles SET name = ?2, revision = ?3, profile_json = ?4,
               golden_front_blob = ?5, golden_back_blob = ?6, updated_at = ?7 WHERE id = ?1"
        } else {
            "INSERT INTO profiles (id, name, revision, profile_json, golden_front_blob,
               golden_back_blob, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)"
        };
        tx.execute(
            sql,
            params![
                id,
                bundle.profile.name,
                bundle.profile.revision,
                serde_json::to_string(&bundle.profile)?,
                front,
                back,
                now_iso()
            ],
        )?;
        tx.commit()?;
        Ok(existing.into_iter().flatten().flatten().collect())
    }

    /// [`Self::import_profile_bundle_with`] with [`ImportPolicy::Replace`].
    pub fn import_profile_bundle(
        &self,
        bundle_path: impl AsRef<Path>,
    ) -> Result<ProfileRecord, StoreError> {
        self.import_profile_bundle_with(bundle_path, ImportPolicy::Replace)
    }

    /// Takes the write lock up front so that what is read stays true until commit.
    fn begin(&self) -> Result<Transaction<'_>, StoreError> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    /// Writes a blob so that it is on disk, complete, before any row refers to it.
    fn write_blob(&self, blob_name: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let target = self.blob_path(blob_name)?;
        let tmp = self.blob_path(&format!("{blob_name}.tmp"))?;
        let result = std::fs::File::create(&tmp)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&tmp, &target));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(result?)
    }

    /// Best effort: a blob that cannot be removed only wastes space.
    fn remove_blob(&self, blob_name: &str) {
        if let Ok(p) = self.blob_path(blob_name) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Copies the files under `src`. With `link` they are hard-linked where the disk allows it, which
/// takes no space. Unfinished files (`.tmp`) and files that vanish meanwhile are left out.
pub fn copy_tree(src: &Path, dst: &Path, link: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&from, &to, link)?;
        } else if kind.is_file() && from.extension().is_none_or(|e| e != "tmp") {
            if link && std::fs::hard_link(&from, &to).is_ok() {
                continue;
            }
            match std::fs::copy(&from, &to) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

/// A bundle that has passed every check.
struct Bundle {
    profile: BoardProfile,
    front: Option<Vec<u8>>,
    back: Option<Vec<u8>>,
}

fn read_bundle(path: &Path) -> Result<Bundle, StoreError> {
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
    let profile = bundle.profile;
    profile.validate()?;
    let front = read_reference(bundle.golden_front_b64, "front", &profile)?;
    let back = read_reference(bundle.golden_back_b64, "back", &profile)?;
    Ok(Bundle {
        profile,
        front,
        back,
    })
}

fn read_reference(
    b64: Option<String>,
    side: &str,
    profile: &BoardProfile,
) -> Result<Option<Vec<u8>>, StoreError> {
    let Some(b64) = b64 else { return Ok(None) };
    let too_big = || StoreError::Validation(format!("{side} reference exceeds size limit"));
    if b64.len() > (MAX_CAPTURE_BYTES as usize) * 2 {
        return Err(too_big());
    }
    let bytes = B64.decode(b64)?;
    if bytes.len() as u64 > MAX_CAPTURE_BYTES {
        return Err(too_big());
    }
    decode_flir_rjpeg_bytes(&bytes, format!("{side}.jpg"), profile.emissivity_override)
        .map_err(|e| StoreError::Validation(format!("{side} reference cannot be read: {e}")))?;
    Ok(Some(bytes))
}

/// `name`, or `name (2)`, `name (3)`… when boards of that name already exist.
fn free_name(conn: &Connection, name: &str) -> Result<String, StoreError> {
    let mut candidate = name.to_string();
    let mut n = 1u32;
    while conn
        .query_row(
            "SELECT 1 FROM profiles WHERE name = ?1",
            params![candidate],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        n += 1;
        let suffix = format!(" ({n})");
        // The profile name limit is counted in characters.
        let base: String = name.chars().take(200 - suffix.len()).collect();
        candidate = base + &suffix;
    }
    Ok(candidate)
}

fn golden_blob_name(profile_id: &str) -> String {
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
    format!("golden_{}_{}.jpg", safe_id, Uuid::new_v4())
}

fn profile_from_row(row: &Row<'_>) -> Result<ProfileRecord, StoreError> {
    Ok(ProfileRecord {
        profile: serde_json::from_str(&row.get::<_, String>(0)?)?,
        golden_front_file: row.get(1)?,
        golden_back_file: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

fn inspection_from_row(row: &Row<'_>) -> Result<InspectionRecord, StoreError> {
    Ok(InspectionRecord {
        id: row.get(0)?,
        profile_id: row.get(1)?,
        side: serde_json::from_str(&row.get::<_, String>(2)?)?,
        mode: serde_json::from_str(&row.get::<_, String>(3)?)?,
        uut_file: row.get(4)?,
        report: serde_json::from_str(&row.get::<_, String>(5)?)?,
        created_at: row.get(6)?,
    })
}

/// Names a row that could not be decoded, by its ID if at least that can be read.
fn row_label(row: &Row<'_>, id_col: usize, rowid_col: usize) -> Result<String, StoreError> {
    match row.get::<_, String>(id_col) {
        Ok(id) => Ok(id),
        Err(_) => Ok(format!("row {}", row.get::<_, i64>(rowid_col)?)),
    }
}

/// Deletes a history row and returns the name of its capture blob.
fn delete_inspection_row(conn: &Connection, id: &str) -> Result<Option<String>, StoreError> {
    let blob = conn
        .query_row(
            "SELECT uut_blob FROM inspections WHERE id = ?1",
            params![id],
            |row| Ok(row.get(0).ok()),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("inspection {id}")))?;
    conn.execute("DELETE FROM inspections WHERE id = ?1", params![id])?;
    Ok(blob)
}

fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}
