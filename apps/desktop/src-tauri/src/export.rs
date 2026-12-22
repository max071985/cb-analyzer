//! Where an HTML report goes: a new folder per export, so an earlier report is never
//! overwritten.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_NAME_CHARS: usize = 60;
const MAX_SAME_NAME: u32 = 1000;

/// Creates a folder under `out_dir` that did not exist before and lets `write` fill it. If
/// `write` fails, that folder, and nothing else, is removed.
pub fn export_into_new_folder(
    out_dir: &Path,
    board_name: &str,
    side: &str,
    now: SystemTime,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let base = format!("{}-{side}-{}", safe_name(board_name), utc_stamp(now));
    let mut folder = out_dir.join(&base);
    let mut n = 1;
    // `create_dir` fails on an existing folder, so one is never reused.
    while let Err(e) = std::fs::create_dir(&folder) {
        if e.kind() != ErrorKind::AlreadyExists || n >= MAX_SAME_NAME {
            return Err(format!("Cannot create the report folder: {e}"));
        }
        n += 1;
        folder = out_dir.join(format!("{base}-{n}"));
    }
    if let Err(e) = write(&folder) {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e);
    }
    Ok(folder)
}

/// Letters of any alphabet and digits survive; everything else becomes one `_`.
fn safe_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().take(MAX_NAME_CHARS) {
        if c.is_alphanumeric() || c == '-' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    match out.trim_matches('_') {
        "" => "board".to_string(),
        trimmed => trimmed.to_string(),
    }
}

/// `YYYYMMDD-HHMMSSZ`. UTC, because the standard library has no local time.
fn utc_stamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from a day count (Howard Hinnant's algorithm), counted from 0000-03-01.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cbexport-{}-{}-{name}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_second_export_never_reuses_a_folder() {
        let out = tmp("twice");
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write = |text: &'static str| {
            move |d: &Path| std::fs::write(d.join("report.html"), text).map_err(|e| e.to_string())
        };
        let a = export_into_new_folder(&out, "Плата 1/..\\x", "front", now, write("a")).unwrap();
        let b = export_into_new_folder(&out, "Плата 1/..\\x", "front", now, write("b")).unwrap();
        assert_eq!(
            a.file_name().unwrap().to_str().unwrap(),
            "Плата_1_x-front-20231114-221320Z"
        );
        assert_eq!(
            b.file_name().unwrap().to_str().unwrap(),
            "Плата_1_x-front-20231114-221320Z-2"
        );
        assert_eq!(a.parent(), Some(out.as_path()));
        assert_eq!(std::fs::read_to_string(a.join("report.html")).unwrap(), "a");
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn a_failed_export_removes_only_its_own_folder() {
        let out = tmp("fail");
        std::fs::write(out.join("keep.txt"), b"x").unwrap();
        let res = export_into_new_folder(&out, "CON", "back", UNIX_EPOCH, |d| {
            std::fs::write(d.join("half.png"), b"x").unwrap();
            Err("disk full".to_string())
        });
        assert_eq!(res.unwrap_err(), "disk full");
        let left: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["keep.txt"]);
        let _ = std::fs::remove_dir_all(&out);
    }
}
