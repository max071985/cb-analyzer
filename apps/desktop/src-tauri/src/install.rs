//! Puts a downloaded build in place of this copy of the app and starts it again.
//!
//! The running app saves a backup of the user's data and hands over to a copy of itself in the
//! `updates` folder (the helper). The helper waits until the app has closed, replaces the program
//! files the way they were installed, and starts the app again whether or not that worked, so the
//! user is never left without it. The next start reads what happened from [`OUTCOME_FILE`].
//!
//! The data folder is the same before and after. Nothing here writes to it, except for the
//! `updates` and `backups` folders.

use crate::lock;
use crate::updater::{InstallKind, parse_version, verify_file};
use cb_store::{Store, copy_tree};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const HELPER_FLAG: &str = "--finish-update";
/// Given to the app when the helper starts it. Only that start may read the outcome: a version too
/// old to know about it leaves it behind, and it would be told much later, when it is not true.
const RESTARTED_FLAG: &str = "--after-update";
const HELPER_EXE: &str = "cb-finish.exe";
const PLAN_FILE: &str = "plan.json";
const OUTCOME_FILE: &str = "outcome.json";
/// Next to the program, so that moving files in and out never crosses a disk.
const STAGING_DIR: &str = ".cb-update";
const BUNDLED_EXE: &str = "cb-desktop.exe";
const DATA_DIR: &str = "data";
const BACKUPS_KEPT: usize = 3;
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Counts the updates prepared by this process. Held while files are cleared away, so that what an
/// earlier update left is never confused with a download that has just begun.
static PREPARED: Mutex<u64> = Mutex::new(0);

/// Update state of the running app.
#[derive(Default)]
pub struct Updates {
    /// A download or a hand-over is going on.
    pub busy: AtomicBool,
    pub cancel: AtomicBool,
    pub ready: Mutex<Option<Ready>>,
}

/// A downloaded and checked build.
#[derive(Debug, Clone)]
pub struct Ready {
    pub version: String,
    pub package: PathBuf,
    pub sha256: String,
}

/// The copy of the app to replace.
pub struct Target {
    pub kind: InstallKind,
    pub exe: PathBuf,
    pub data_dir: PathBuf,
    pub version: String,
}

/// What the helper has to do, and what the next start has to know.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Plan {
    kind: InstallKind,
    package: PathBuf,
    sha256: String,
    exe: PathBuf,
    /// The data folder can be given relative to it.
    working_dir: Option<PathBuf>,
    from_version: String,
    version: String,
    boards: i64,
    inspections: i64,
    backup: PathBuf,
    /// What was open, for the user interface.
    resume: serde_json::Value,
    #[serde(default)]
    error: Option<String>,
}

/// How the last update went, told once at the next start.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateReport {
    pub version: String,
    pub from_version: String,
    pub installed: bool,
    pub error: Option<String>,
    /// Fewer boards or inspections than before the update.
    pub data_missing: bool,
    pub backup: String,
    pub resume: serde_json::Value,
}

// ---------------------------------------------------------------------------------------
// How this copy was installed
// ---------------------------------------------------------------------------------------

#[cfg(windows)]
pub fn install_kind(exe_dir: &Path) -> InstallKind {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const NAME: &str = "CB Analyzer";
    let text = |key: &RegKey, name: &str| key.get_value::<String, _>(name).unwrap_or_default();

    let by_setup = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{UNINSTALL}\{NAME}"))
        .is_ok_and(|k| is_same_dir(&text(&k, "InstallLocation"), exe_dir));
    if by_setup {
        return InstallKind::Setup;
    }
    // MSI packages are listed under a product code that differs for every version.
    let by_msi = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(UNINSTALL)
        .is_ok_and(|all| {
            all.enum_keys()
                .flatten()
                .filter_map(|id| all.open_subkey(id).ok())
                .any(|k| {
                    text(&k, "DisplayName") == NAME
                        && text(&k, "UninstallString").to_ascii_lowercase().contains("msiexec")
                        && is_same_dir(&text(&k, "InstallLocation"), exe_dir)
                })
        });
    if by_msi {
        InstallKind::Msi
    } else if crate::is_portable(exe_dir) {
        InstallKind::Portable
    } else {
        InstallKind::Unknown
    }
}

#[cfg(not(windows))]
pub fn install_kind(_exe_dir: &Path) -> InstallKind {
    InstallKind::Unknown
}

#[cfg(windows)]
fn is_same_dir(registered: &str, dir: &Path) -> bool {
    let registered = registered.trim_matches('"');
    if registered.is_empty() {
        return false;
    }
    match (Path::new(registered).canonicalize(), dir.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------
// In the running app
// ---------------------------------------------------------------------------------------

fn updates_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("updates")
}

/// Makes room for a download. Finds out now, not after the app has closed, if a portable copy
/// cannot change its own folder.
pub fn prepare(target: &Target) -> Result<PathBuf, String> {
    let mut prepared = lock(&PREPARED);
    *prepared += 1;
    let dir = updates_dir(&target.data_dir);
    fresh_dir(&dir).map_err(|e| format!("Could not save the download: {e}"))?;
    if target.kind == InstallKind::Portable {
        let staging = program_dir(&target.exe)?.join(STAGING_DIR);
        fresh_dir(&staging)
            .and_then(|()| std::fs::write(staging.join("test"), b""))
            .map_err(|e| format!("The program folder cannot be changed: {e}"))?;
    }
    Ok(dir)
}

fn fresh_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::create_dir_all(dir)
}

fn program_dir(exe: &Path) -> Result<&Path, String> {
    exe.parent().ok_or_else(|| "The program folder was not found.".to_string())
}

/// Backs up the user's data and starts the helper. The caller closes the app afterwards. An
/// update never goes ahead without a backup.
pub fn hand_over(
    store: &Mutex<Store>,
    target: &Target,
    ready: &Ready,
    resume: serde_json::Value,
) -> Result<(), String> {
    verify_file(&ready.package, &ready.sha256)?;
    let failed = |e: std::io::Error| format!("The update could not be started: {e}");
    let (backup, (boards, inspections)) = {
        let store = lock(store);
        let backup = back_up(&store, &target.data_dir, &target.version)
            .map_err(|e| format!("Your data could not be backed up, so nothing was changed: {e}"))?;
        (backup, store.counts().map_err(|e| e.to_string())?)
    };
    let plan = Plan {
        kind: target.kind,
        package: std::path::absolute(&ready.package).map_err(failed)?,
        sha256: ready.sha256.clone(),
        exe: target.exe.clone(),
        working_dir: std::env::current_dir().ok(),
        from_version: target.version.clone(),
        version: ready.version.clone(),
        boards,
        inspections,
        backup: std::path::absolute(&backup).unwrap_or(backup),
        resume,
        error: None,
    };
    let dir = std::path::absolute(updates_dir(&target.data_dir)).map_err(failed)?;
    let plan_path = dir.join(PLAN_FILE);
    write_json(&plan_path, &plan).map_err(failed)?;
    let helper = dir.join(HELPER_EXE);
    std::fs::copy(&target.exe, &helper).map_err(failed)?;
    let mut child = Command::new(&helper)
        .arg(HELPER_FLAG)
        .arg(&plan_path)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    // Windows closes this end of the pipe when the app is gone; that is what the helper waits for.
    std::mem::forget(child.stdin.take());
    Ok(())
}

fn write_json(path: &Path, plan: &Plan) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(plan)?)?;
    std::fs::rename(&tmp, path)
}

/// Copies the boards, references, history, themes and imported captures to `backups`.
fn back_up(store: &Store, data_dir: &Path, version: &str) -> Result<PathBuf, String> {
    let text = |e: std::io::Error| e.to_string();
    let backups = data_dir.join("backups");
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let done = backups.join(format!("{secs}-v{version}"));
    // Named as finished only when it is.
    let partial = backups.join("partial");
    fresh_dir(&partial).map_err(text)?;
    store.backup_to(&partial).map_err(|e| e.to_string())?;
    for (name, link) in [("themes", false), ("camera-imports", true)] {
        let src = data_dir.join(name);
        if src.is_dir() {
            copy_tree(&src, &partial.join(name), link).map_err(text)?;
        }
    }
    let _ = std::fs::remove_dir_all(&done);
    std::fs::rename(&partial, &done).map_err(text)?;
    drop_old_backups(&backups);
    Ok(done)
}

fn drop_old_backups(backups: &Path) {
    let Ok(entries) = std::fs::read_dir(backups) else {
        return;
    };
    let mut found: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            Some((name.split_once("-v")?.0.parse().ok()?, e.path()))
        })
        .collect();
    found.sort();
    for (_, path) in found.iter().rev().skip(BACKUPS_KEPT) {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Whether the helper started this process as the app.
pub fn started_after_update() -> bool {
    std::env::args_os().any(|a| a == RESTARTED_FLAG)
}

/// How the last update went, if one has just finished. Clears away what it left behind.
pub fn take_report(target: &Target, counts: Option<(i64, i64)>) -> Option<UpdateReport> {
    let dir = updates_dir(&target.data_dir);
    let path = dir.join(OUTCOME_FILE);
    let plan: Plan = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let _ = std::fs::remove_file(&path);
    let installed = match (parse_version(&target.version), parse_version(&plan.version)) {
        (Some(running), Some(wanted)) => running.cmp_precedence(&wanted).is_eq(),
        _ => false,
    };
    let mut leftovers = vec![dir];
    if installed && let Ok(program) = program_dir(&target.exe) {
        // The previous program files. After a failure they may still be needed.
        leftovers.push(program.join(STAGING_DIR));
    }
    // The helper may need a moment to end.
    let before = *lock(&PREPARED);
    std::thread::spawn(move || {
        for _ in 0..20 {
            let prepared = lock(&PREPARED);
            if *prepared != before {
                return;
            }
            leftovers.retain(|d| d.exists() && std::fs::remove_dir_all(d).is_err());
            if leftovers.is_empty() {
                return;
            }
            drop(prepared);
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    Some(UpdateReport {
        installed,
        error: plan
            .error
            .filter(|_| !installed)
            .or_else(|| (!installed).then(|| "The program files were not replaced.".into())),
        data_missing: counts.is_none_or(|(b, i)| b < plan.boards || i < plan.inspections),
        version: plan.version,
        from_version: plan.from_version,
        backup: plan.backup.display().to_string(),
        resume: plan.resume,
    })
}

// ---------------------------------------------------------------------------------------
// In the helper
// ---------------------------------------------------------------------------------------

/// Does the helper's work if this process was started as the helper.
pub fn ran_as_helper() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != HELPER_FLAG) {
        return false;
    }
    if let Some(path) = args.next().map(PathBuf::from)
        && let Some(plan) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok())
    {
        wait_for_app_to_close();
        finish(plan, &path);
    }
    true
}

fn wait_for_app_to_close() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = tx.send(());
    });
    // If it hangs, go on: installers close it themselves, and files in use can be moved.
    let _ = rx.recv_timeout(Duration::from_secs(60));
}

fn finish(mut plan: Plan, plan_path: &Path) {
    plan.error = replace_program(&plan).err();
    let _ = write_json(&plan_path.with_file_name(OUTCOME_FILE), &plan);
    let mut app = Command::new(&plan.exe);
    app.arg(RESTARTED_FLAG);
    app.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(dir) = plan.working_dir.as_ref().filter(|d| d.is_dir()) {
        app.current_dir(dir);
    }
    if let Err(e) = app.spawn() {
        let why = plan.error.unwrap_or_else(|| e.to_string());
        crate::show_startup_error(&restart_error_text(&plan.exe, &plan.backup, &why));
    }
}

fn restart_error_text(exe: &Path, backup: &Path, reason: &str) -> String {
    let (exe, backup) = (exe.display(), backup.display());
    format!(
        "CB Analyzer could not be started after the update. Your boards are safe. Install the \
         app again from its download page.\n\n\
         Program: {exe}\nBackup of your data: {backup}\nReason: {reason}\n\n\
         Не удалось запустить CB Analyzer после обновления. Ваши платы не пострадали. Установите \
         программу заново со страницы загрузки.\n\n\
         Программа: {exe}\nРезервная копия данных: {backup}\nПричина: {reason}"
    )
}

fn replace_program(plan: &Plan) -> Result<(), String> {
    verify_file(&plan.package, &plan.sha256)?;
    match plan.kind {
        InstallKind::Portable => swap_files(&plan.package, &plan.exe),
        InstallKind::Setup => run_setup(&plan.package, program_dir(&plan.exe)?),
        InstallKind::Msi => run_msi(&plan.package),
        InstallKind::Unknown => Err("This copy cannot replace itself.".into()),
    }
}

/// With `/UPDATE` the setup program writes over the installed files. It does not run the
/// uninstaller, the only thing that can delete the user's data.
#[cfg(windows)]
fn run_setup(setup: &Path, program_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let status = Command::new(setup)
        .args(["/S", "/UPDATE"])
        // NSIS takes the rest of the line as the folder, and no quotes.
        .raw_arg(format!("/D={}", program_dir.display()))
        .status()
        .map_err(|e| format!("The setup program could not be started: {e}"))?;
    match status.code() {
        Some(0) => Ok(()),
        code => Err(format!("The setup program failed (code {}).", code.unwrap_or(-1))),
    }
}

/// `/passive` shows progress and lets Windows ask for permission, which `/quiet` would not.
#[cfg(windows)]
fn run_msi(package: &Path) -> Result<(), String> {
    const CANCELLED_BY_USER: i32 = 1602;
    const RESTART_NEEDED: i32 = 3010;
    let status = Command::new(crate::updater::system32_path("msiexec.exe"))
        .arg("/i")
        .arg(package)
        .args(["/passive", "/norestart"])
        .status()
        .map_err(|e| format!("The setup program could not be started: {e}"))?;
    match status.code() {
        Some(0 | RESTART_NEEDED) => Ok(()),
        Some(CANCELLED_BY_USER) => Err("The installation was cancelled.".into()),
        code => Err(format!("The setup program failed (code {}).", code.unwrap_or(-1))),
    }
}

#[cfg(not(windows))]
fn run_setup(_setup: &Path, _program_dir: &Path) -> Result<(), String> {
    Err("This copy cannot replace itself.".into())
}

#[cfg(not(windows))]
fn run_msi(_package: &Path) -> Result<(), String> {
    Err("This copy cannot replace itself.".into())
}

/// Replaces a portable copy's files with those in the archive, all of them or none. Files that
/// are not in the archive stay, and the data folder is never touched.
fn swap_files(archive: &Path, exe: &Path) -> Result<(), String> {
    let program = program_dir(exe)?;
    let staging = program.join(STAGING_DIR);
    let (new, old) = (staging.join("new"), staging.join("old"));
    let unpack_failed = |e: std::io::Error| format!("The download could not be unpacked: {e}");
    fresh_dir(&new).map_err(unpack_failed)?;
    fresh_dir(&old).map_err(unpack_failed)?;
    let mut files = unpack(archive, &new)?;
    // The program comes last: until then a power cut leaves the old one working.
    files.sort_by_key(|f| f == Path::new(BUNDLED_EXE));
    if files.last().is_none_or(|f| f != Path::new(BUNDLED_EXE)) {
        return Err("The download does not contain the program.".into());
    }

    let mut moved: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut swap = |file: &Path| -> std::io::Result<()> {
        // The user may have renamed the program.
        let target = if file == Path::new(BUNDLED_EXE) { exe.to_path_buf() } else { program.join(file) };
        if file == Path::new("portable.txt") && target.exists() {
            return Ok(());
        }
        let saved = if target.exists() {
            let saved = old.join(file);
            move_file(&target, &saved)?;
            Some(saved)
        } else {
            None
        };
        moved.push((target.clone(), saved));
        move_file(&new.join(file), &target)
    };
    let Err(e) = files.iter().try_for_each(|f| swap(f)) else {
        return Ok(());
    };
    let mut undone = true;
    for (target, saved) in moved.iter().rev() {
        let _ = std::fs::remove_file(target);
        if let Some(saved) = saved {
            undone &= move_file(saved, target).is_ok();
        }
    }
    if undone {
        let _ = std::fs::remove_dir_all(&staging);
        Err(format!("The program files could not be replaced: {e}"))
    } else {
        Err(format!("The program files could not be replaced: {e}. The previous ones are in {}", old.display()))
    }
}

/// Virus scanners open new files for a moment, so a refusal is not final at once.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries < 15 && e.kind() != std::io::ErrorKind::NotFound => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            done => return done,
        }
    }
}

/// Unpacks the program files and returns their paths. Anything in a data folder is left out.
fn unpack(archive: &Path, into: &Path) -> Result<Vec<PathBuf>, String> {
    let failed = |e: String| format!("The download could not be unpacked: {e}");
    let file = std::fs::File::open(archive).map_err(|e| failed(e.to_string()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| failed(e.to_string()))?;
    let mut left = MAX_UNPACKED_BYTES;
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| failed(e.to_string()))?;
        // Archives made by Windows PowerShell separate folders with backslashes.
        let name = entry.name().replace('\\', "/");
        if name.ends_with('/') {
            continue;
        }
        let Some(path) = safe_path(&name) else {
            return Err(failed(format!("unexpected file {name}")));
        };
        let top = name.split('/').next().unwrap_or_default();
        if [DATA_DIR, STAGING_DIR].iter().any(|d| top.eq_ignore_ascii_case(d)) {
            continue;
        }
        let target = into.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| failed(e.to_string()))?;
        }
        let mut out = std::fs::File::create(&target).map_err(|e| failed(e.to_string()))?;
        let written = std::io::copy(&mut (&mut entry).take(left + 1), &mut out)
            .map_err(|e| failed(e.to_string()))?;
        left = left.checked_sub(written).ok_or_else(|| failed("it is too large".into()))?;
        files.push(path);
    }
    Ok(files)
}

/// A relative path that stays inside its folder and means the same to Windows as it looks.
fn safe_path(name: &str) -> Option<PathBuf> {
    let ok = |part: &str| {
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.chars().any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    };
    name.split('/').all(ok).then(|| name.split('/').collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cb_core::BoardProfile;
    use std::io::Write;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("cb-install-{}-{name}", std::process::id()));
        fresh_dir(&d).unwrap();
        Dir(d)
    }

    fn put(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn archive(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A portable copy whose program was renamed, with data and a file of the user's own.
    fn portable(name: &str) -> (Dir, PathBuf, PathBuf) {
        let root = tmp(name);
        let app = root.0.join("app");
        put(app.join("My CB.exe"), "old program");
        put(app.join("portable.txt"), "mine");
        put(app.join("manual/a.html"), "old a");
        put(app.join("manual/notes.txt"), "my notes");
        put(app.join("data/cb_analyzer.db"), "boards");
        let zip = root.0.join("new.zip");
        (root, app, zip)
    }

    #[test]
    fn a_portable_copy_gets_the_new_files_and_keeps_everything_else() {
        let (_root, app, zip) = portable("swap");
        archive(&zip, &[
            ("cb-desktop.exe", "new program"),
            ("portable.txt", "new"),
            (r"manual\a.html", "new a"),
            ("manual/b/c.html", "new c"),
            ("data/cb_analyzer.db", "empty"),
            ("DATA/blobs/x", "empty"),
        ]);
        swap_files(&zip, &app.join("My CB.exe")).unwrap();
        assert_eq!(read(app.join("My CB.exe")), "new program");
        assert_eq!(read(app.join("manual/a.html")), "new a");
        assert_eq!(read(app.join("manual/b/c.html")), "new c");
        assert_eq!(read(app.join("manual/notes.txt")), "my notes");
        assert_eq!(read(app.join("portable.txt")), "mine");
        assert_eq!(read(app.join("data/cb_analyzer.db")), "boards");
        assert!(!app.join("data/blobs").exists() && !app.join("cb-desktop.exe").exists());
    }

    /// A file held open by another program stops the swap half-way.
    #[cfg(windows)]
    #[test]
    fn a_swap_that_fails_half_way_is_undone() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_root, app, zip) = portable("undo");
        archive(&zip, &[
            ("cb-desktop.exe", "new program"),
            ("manual/a.html", "new a"),
            ("manual/added.html", "new"),
        ]);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(app.join("My CB.exe")).unwrap();
        let e = swap_files(&zip, &app.join("My CB.exe")).unwrap_err();
        drop(held);
        assert!(e.starts_with("The program files could not be replaced"), "{e}");
        assert_eq!(read(app.join("My CB.exe")), "old program");
        assert_eq!(read(app.join("manual/a.html")), "old a");
        assert!(!app.join("manual/added.html").exists());
        assert_eq!(read(app.join("data/cb_analyzer.db")), "boards");
        assert!(!app.join(STAGING_DIR).exists());
    }

    #[test]
    fn a_bad_archive_changes_nothing() {
        let (_root, app, zip) = portable("bad");
        for files in [
            &[("manual/a.html", "new a")][..],
            &[("cb-desktop.exe", "new"), ("../evil.exe", "x")],
            &[("cb-desktop.exe", "new"), ("C:/evil.exe", "x")],
            &[("cb-desktop.exe", "new"), ("data./cb_analyzer.db", "x")],
            &[("cb-desktop.exe", "new"), ("/evil.exe", "x")],
        ] {
            archive(&zip, files);
            assert!(swap_files(&zip, &app.join("My CB.exe")).is_err(), "{files:?}");
            assert_eq!(read(app.join("My CB.exe")), "old program");
            assert_eq!(read(app.join("manual/a.html")), "old a");
        }
        std::fs::write(&zip, b"not a zip").unwrap();
        assert!(swap_files(&zip, &app.join("My CB.exe")).is_err());
    }

    fn target(root: &Dir, version: &str) -> Target {
        Target {
            kind: InstallKind::Portable,
            exe: root.0.join("app/cb.exe"),
            data_dir: root.0.join("app/data"),
            version: version.into(),
        }
    }

    fn store_with_board(data: &Path) -> Store {
        let store = Store::open(data).unwrap();
        store
            .upsert_profile(&BoardProfile { id: "b".into(), name: "B".into(), ..Default::default() })
            .unwrap();
        store
    }

    #[test]
    fn backups_are_complete_and_only_the_last_few_are_kept() {
        let root = tmp("backup");
        let store = store_with_board(&root.0);
        put(root.0.join("themes/mine.cbtheme"), "theme");
        put(root.0.join("camera-imports/FLIR1.jpg"), "capture");
        for secs in [1, 2, 3] {
            put(root.0.join(format!("backups/{secs}-v0.1.0/cb_analyzer.db")), "old");
        }
        put(root.0.join("backups/my own copy/x"), "mine");
        let made = back_up(&store, &root.0, "0.4.0").unwrap();
        assert_eq!(read(made.join("themes/mine.cbtheme")), "theme");
        assert_eq!(read(made.join("camera-imports/FLIR1.jpg")), "capture");
        assert_eq!(Store::open(&made).unwrap().counts().unwrap(), (1, 0));
        let exists = |n: &str| root.0.join("backups").join(n).exists();
        assert!(!exists("1-v0.1.0") && exists("2-v0.1.0") && exists("3-v0.1.0"));
        assert!(exists("my own copy") && !exists("partial"));
    }

    #[test]
    fn nothing_starts_when_the_backup_or_the_download_is_bad() {
        let root = tmp("refuse");
        let t = target(&root, "0.4.0");
        let store = Mutex::new(store_with_board(&t.data_dir));
        let dir = prepare(&t).unwrap();
        let package = dir.join("new.zip");
        std::fs::write(&package, b"abc").unwrap();
        let mut ready = Ready { version: "0.5.0".into(), package, sha256: "00".repeat(32) };
        let e = hand_over(&store, &t, &ready, serde_json::Value::Null).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        ready.sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into();
        // A file where the backups folder should be.
        std::fs::write(t.data_dir.join("backups"), b"").unwrap();
        let e = hand_over(&store, &t, &ready, serde_json::Value::Null).unwrap_err();
        assert!(e.starts_with("Your data could not be backed up"), "{e}");
        assert!(!dir.join(HELPER_EXE).exists());
    }

    #[test]
    fn the_next_start_learns_how_it_went_once() {
        let root = tmp("report");
        let plan = |error: Option<&str>| {
            let p = Plan {
                kind: InstallKind::Portable,
                package: "p".into(),
                sha256: String::new(),
                exe: root.0.join("app/cb.exe"),
                working_dir: None,
                from_version: "0.4.0".into(),
                version: "0.5.0".into(),
                boards: 2,
                inspections: 5,
                backup: "b".into(),
                resume: serde_json::json!({ "side": "back" }),
                error: error.map(Into::into),
            };
            // Also stops the clean-up after the report before.
            let dir = prepare(&target(&root, "0.4.0")).unwrap();
            write_json(&dir.join(OUTCOME_FILE), &p).unwrap();
        };
        plan(None);
        let r = take_report(&target(&root, "0.5.0"), Some((2, 5))).unwrap();
        assert!(r.installed && r.error.is_none() && !r.data_missing);
        assert_eq!(r.resume["side"], "back");
        assert!(take_report(&target(&root, "0.5.0"), Some((2, 5))).is_none());

        plan(None);
        let r = take_report(&target(&root, "0.5.0"), Some((1, 5))).unwrap();
        assert!(r.data_missing);

        plan(Some("The installation was cancelled."));
        let r = take_report(&target(&root, "0.4.0"), Some((2, 5))).unwrap();
        assert!(!r.installed && r.error.as_deref() == Some("The installation was cancelled."));

        // The installer said it worked, but the old version started.
        plan(None);
        let r = take_report(&target(&root, "0.4.0"), Some((2, 5))).unwrap();
        assert!(!r.installed && r.error.is_some());
    }
}
