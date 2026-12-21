//! Theme files (`.cbtheme`): validation, install, list, remove, export.
//!
//! A theme is data, never CSS. Everything here is a pure function over a directory path so it
//! can be unit-tested without Tauri. Themes come from strangers, so ids are checked by hand
//! before they are ever joined into a path, sizes are checked before reading, and colours
//! are hex only.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const MAX_THEME_BYTES: u64 = 64 * 1024;
pub const EXTENSION: &str = "cbtheme";
const MAX_FILES_SCANNED: usize = 500;
const RESERVED_IDS: [&str; 6] = [
    "system",
    "bench",
    "graphite",
    "soldermask",
    "violet",
    "high-contrast",
];
const OPTIONAL_COLORS: [&str; 10] = [
    "surface", "raised", "border", "muted", "onAccent", "hot", "cold", "ok", "warn", "stage",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeColors {
    pub background: String,
    pub text: String,
    pub accent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    #[serde(default, rename = "onAccent", skip_serializing_if = "Option::is_none")]
    pub on_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeDef {
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub appearance: String,
    pub colors: ThemeColors,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkippedTheme {
    pub file: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeList {
    pub themes: Vec<ThemeDef>,
    pub dir: String,
    pub skipped: Vec<SkippedTheme>,
}

// ---------------------------------------------------------------- id checks

fn is_reserved(id: &str) -> bool {
    RESERVED_IDS.contains(&id)
}

fn is_device_name(id: &str) -> bool {
    if matches!(id, "con" | "prn" | "aux" | "nul") {
        return true;
    }
    let b = id.as_bytes();
    b.len() == 4 && (id.starts_with("com") || id.starts_with("lpt")) && (b'1'..=b'9').contains(&b[3])
}

/// `^[a-z0-9][a-z0-9-]{0,39}$`, plus Windows device names rejected.
pub fn check_id_shape(id: &str) -> Result<(), String> {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > 40 {
        return Err("id must be 1 to 40 characters".into());
    }
    let first_ok = b[0].is_ascii_lowercase() || b[0].is_ascii_digit();
    let rest_ok = b[1..]
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if !first_ok || !rest_ok {
        return Err(
            "id may only use lowercase letters, digits and hyphens, and must not start with a hyphen"
                .into(),
        );
    }
    if is_device_name(id) {
        return Err("id is a reserved system name; pick another".into());
    }
    Ok(())
}

fn check_installable_id(id: &str) -> Result<(), String> {
    check_id_shape(id)?;
    if is_reserved(id) {
        return Err(format!(
            "id \"{id}\" is used by a built-in theme; pick another"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- validation

fn is_hex_colour(s: &str) -> bool {
    let Some(h) = s.strip_prefix('#') else {
        return false;
    };
    (h.len() == 3 || h.len() == 6) && h.bytes().all(|c| c.is_ascii_hexdigit())
}

fn bad_colour(key: &str) -> String {
    format!("colors.{key} must be a hex colour like #e8a33d")
}

fn text_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    required: bool,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => {
            if required {
                Err(format!("{key} is missing"))
            } else {
                Ok(None)
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            let n = t.chars().count();
            if n < min || n > max {
                return Err(if min == 0 {
                    format!("{key} must be at most {max} characters")
                } else {
                    format!("{key} must be {min} to {max} characters")
                });
            }
            if t.chars().any(char::is_control) {
                return Err(format!("{key} must not contain control characters"));
            }
            if n == 0 {
                return Ok(None);
            }
            Ok(Some(t.to_string()))
        }
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// Validates parsed JSON. `allow_reserved` is only true when exporting a built-in theme.
fn validate_value(v: &Value, allow_reserved: bool) -> Result<ThemeDef, String> {
    let obj = v.as_object().ok_or("A theme file must be a JSON object")?;

    match obj.get("schema") {
        Some(Value::Number(n)) if n.as_u64() == Some(1) => {}
        Some(_) => return Err("schema must be 1".into()),
        None => return Err("schema is missing (it must be 1)".into()),
    }

    let id = match obj.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err("id must be text".into()),
        None => return Err("id is missing".into()),
    };
    if allow_reserved {
        check_id_shape(&id)?;
    } else {
        check_installable_id(&id)?;
    }

    let name = text_field(obj, "name", 1, 40, true)?.ok_or("name is missing")?;
    let author = text_field(obj, "author", 0, 60, false)?;
    let version = text_field(obj, "version", 0, 20, false)?;

    let appearance = match obj.get("appearance") {
        Some(Value::String(s)) if s == "light" || s == "dark" => s.clone(),
        Some(_) => return Err("appearance must be \"light\" or \"dark\"".into()),
        None => return Err("appearance is missing (\"light\" or \"dark\")".into()),
    };

    let colors = obj
        .get("colors")
        .and_then(Value::as_object)
        .ok_or("colors is missing")?;
    let req =|key: &str| -> Result<String, String> {
        match colors.get(key) {
            None | Some(Value::Null) => Err(format!("colors.{key} is missing")),
            Some(Value::String(s)) if is_hex_colour(s) => Ok(s.clone()),
            Some(_) => Err(bad_colour(key)),
        }
    };
    let background = req("background")?;
    let text = req("text")?;
    let accent = req("accent")?;
    let opt = |key: &str| -> Result<Option<String>, String> {
        debug_assert!(OPTIONAL_COLORS.contains(&key));
        match colors.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if is_hex_colour(s) => Ok(Some(s.clone())),
            Some(_) => Err(bad_colour(key)),
        }
    };
    let theme_colors = ThemeColors {
        background,
        text,
        accent,
        surface: opt("surface")?,
        raised: opt("raised")?,
        border: opt("border")?,
        muted: opt("muted")?,
        on_accent: opt("onAccent")?,
        hot: opt("hot")?,
        cold: opt("cold")?,
        ok: opt("ok")?,
        warn: opt("warn")?,
        stage: opt("stage")?,
    };

    let radius = match obj.get("radius") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => {
            let r = n.as_f64().unwrap_or(f64::NAN);
            if !(0.0..=16.0).contains(&r) {
                return Err("radius must be a number from 0 to 16".into());
            }
            Some(r)
        }
        Some(_) => return Err("radius must be a number from 0 to 16".into()),
    };

    Ok(ThemeDef {
        schema: 1,
        id,
        name,
        author,
        version,
        appearance,
        colors: theme_colors,
        radius,
    })
}

/// Parses and validates theme bytes (BOM tolerated, size limit enforced).
pub fn parse_theme_bytes(bytes: &[u8], allow_reserved: bool) -> Result<ThemeDef, String> {
    if bytes.len() as u64 > MAX_THEME_BYTES {
        return Err("Theme file is too large (the limit is 64 KB)".into());
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| "Theme file is not valid UTF-8 text")?;
    let value: Value = serde_json::from_str(text)
        .map_err(|e| format!("Not a valid JSON file (line {}, column {})", e.line(), e.column()))?;
    validate_value(&value, allow_reserved)
}

/// Validates a theme object received from the UI (used before exporting).
pub fn validate_def(def: &ThemeDef, allow_reserved: bool) -> Result<ThemeDef, String> {
    let value = serde_json::to_value(def).map_err(|e| e.to_string())?;
    validate_value(&value, allow_reserved)
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| describe_io(&e, "read"))?;
    if !meta.is_file() {
        return Err("That is not a file".into());
    }
    if meta.len() > MAX_THEME_BYTES {
        return Err("Theme file is too large (the limit is 64 KB)".into());
    }
    let file = std::fs::File::open(path).map_err(|e| describe_io(&e, "read"))?;
    let mut buf = Vec::new();
    // The file may grow between metadata and read: never read more than the limit + 1.
    file.take(MAX_THEME_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| describe_io(&e, "read"))?;
    Ok(buf)
}

fn describe_io(e: &std::io::Error, verb: &str) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => format!("Could not {verb} the file: it does not exist"),
        std::io::ErrorKind::PermissionDenied => {
            format!("Could not {verb} the file: access denied")
        }
        _ => format!("Could not {verb} the file: {e}"),
    }
}

pub fn read_theme_file(path: &Path, allow_reserved: bool) -> Result<ThemeDef, String> {
    parse_theme_bytes(&read_limited(path)?, allow_reserved)
}

fn theme_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.{EXTENSION}"))
}

fn serialize(def: &ThemeDef) -> Result<String, String> {
    serde_json::to_string_pretty(def).map_err(|e| e.to_string())
}

/// Writes to a temp file next to `target`, then renames over it.
fn write_atomic(target: &Path, contents: &str) -> Result<(), String> {
    let parent = target.parent().ok_or("Bad destination path")?;
    let stem = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Bad destination path")?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, contents) {
        let _ = std::fs::remove_file(&tmp);
        return Err(describe_io(&e, "write"));
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(describe_io(&e, "write"));
    }
    Ok(())
}

// ---------------------------------------------------------------- operations

pub fn list_themes_in(dir: &Path) -> ThemeList {
    let mut themes = Vec::new();
    let mut skipped = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut entries: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
            })
            .collect();
        entries.sort();
        entries.truncate(MAX_FILES_SCANNED);
        for path in entries {
            let file = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            match read_theme_file(&path, false) {
                Ok(def) => {
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    if stem != def.id {
                        skipped.push(SkippedTheme {
                            file,
                            reason: format!(
                                "File name must match the theme id; rename it to {}.{EXTENSION}",
                                def.id
                            ),
                        });
                    } else {
                        themes.push(def);
                    }
                }
                Err(reason) => skipped.push(SkippedTheme { file, reason }),
            }
        }
    }
    themes.sort_by(|a, b| a.id.cmp(&b.id));
    ThemeList {
        themes,
        dir: dir.display().to_string(),
        skipped,
    }
}

pub fn install_theme_in(dir: &Path, src: &Path) -> Result<ThemeDef, String> {
    let def = read_theme_file(src, false)?;
    std::fs::create_dir_all(dir).map_err(|e| describe_io(&e, "write"))?;
    let target = theme_path(dir, &def.id);
    // Installing the very file that is already in the themes folder: nothing to do, and
    // above all do not truncate it.
    if let (Ok(a), Ok(b)) = (src.canonicalize(), target.canonicalize())
        && a == b
    {
        return Ok(def);
    }
    write_atomic(&target, &serialize(&def)?)?;
    Ok(def)
}

pub fn remove_theme_in(dir: &Path, id: &str) -> Result<(), String> {
    check_id_shape(id)?;
    if is_reserved(id) {
        return Err("Built-in themes can't be removed".into());
    }
    let path = theme_path(dir, id);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err("That theme is not installed".into())
        }
        Err(e) => Err(describe_io(&e, "remove")),
    }
}

/// Validates `def` (built-in ids allowed) and writes it to `out_path` (`.cbtheme` appended if
/// missing). Returns the final path.
pub fn export_theme_to(def: &ThemeDef, out_path: &Path) -> Result<PathBuf, String> {
    let clean = validate_def(def, true)?;
    let mut out = out_path.to_path_buf();
    if !out
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
    {
        let mut s = out.into_os_string();
        s.push(format!(".{EXTENSION}"));
        out = PathBuf::from(s);
    }
    write_atomic(&out, &serialize(&clean)?)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cbtheme-test-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn good(id: &str) -> String {
        format!(
            r##"{{"schema":1,"id":"{id}","name":"Kapton","appearance":"dark",
            "colors":{{"background":"#1a1206","text":"#f6ead2","accent":"#e8a33d"}},"radius":8}}"##
        )
    }

    fn parse(s: &str) -> Result<ThemeDef, String> {
        parse_theme_bytes(s.as_bytes(), false)
    }

    #[test]
    fn accepts_valid_and_omits_none_when_serialized() {
        let d = parse(&good("kapton")).unwrap();
        assert_eq!(d.id, "kapton");
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.contains("author") && !json.contains("surface") && !json.contains("null"));
        assert!(json.contains("\"radius\":8"));
    }

    #[test]
    fn on_accent_key_is_camel_case() {
        let s = good("kapton").replace(
            r##""accent":"#e8a33d""##,
            r##""accent":"#e8a33d","onAccent":"#000""##,
        );
        let d = parse(&s).unwrap();
        assert_eq!(d.colors.on_accent.as_deref(), Some("#000"));
        assert!(serde_json::to_string(&d).unwrap().contains("onAccent"));
    }

    #[test]
    fn rejects_bad_fields_with_plain_messages() {
        let cases: Vec<(String, &str)> = vec![
            (good("kapton").replace("\"schema\":1", "\"schema\":2"), "schema must be 1"),
            (good("kapton").replace("#e8a33d", "red"), "colors.accent must be a hex colour like #e8a33d"),
            (good("kapton").replace("#e8a33d", "rgb(1,2,3)"), "colors.accent"),
            (good("kapton").replace("#e8a33d", "url(x)"), "colors.accent"),
            (good("kapton").replace("#e8a33d", "#e8a33dff"), "colors.accent"),
            (good("kapton").replace("#e8a33d", "#e8a33g"), "colors.accent"),
            (good("kapton").replace("\"dark\"", "\"blue\""), "appearance"),
            (good("kapton").replace("\"radius\":8", "\"radius\":17"), "radius"),
            (good("kapton").replace("\"radius\":8", "\"radius\":-1"), "radius"),
            (good("kapton").replace("\"radius\":8", "\"radius\":\"8\""), "radius"),
            (good("kapton").replace("Kapton", ""), "name"),
            (good("kapton").replace("Kapton", &"x".repeat(41)), "name"),
            (good("kapton").replace("\"radius\":8", "\"author\":\"a\",\"version\":\"1.0.0.0.0.0.0.0.0.0.0.0\""), "version"),
            (good("kapton").replace("\"radius\":8", &format!("\"author\":\"{}\"", "a".repeat(61))), "author"),
            (good("kapton").replace(",\"accent\":\"#e8a33d\"", ""), "colors.accent is missing"),
            ("[]".into(), "JSON object"),
            ("not json".into(), "valid JSON"),
        ];
        for (input, want) in cases {
            let err = parse(&input).expect_err(&input);
            assert!(err.contains(want), "{err:?} should contain {want:?} for {input}");
        }
    }

    #[test]
    fn rejects_bad_optional_colour() {
        let s = good("kapton").replace(
            r##""accent":"#e8a33d""##,
            r##""accent":"#e8a33d","hot":"javascript:1""##,
        );
        assert!(parse(&s).unwrap_err().contains("colors.hot"));
    }

    #[test]
    fn rejects_bad_ids_before_any_path_use() {
        for id in [
            "../x", "a/b", "a\\b", "", "-x", "A", "a b", "a.b", "..", ".", "x:y",
            "con", "prn", "aux", "nul", "com1", "com9", "lpt1", "lpt9", "é",
        ] {
            assert!(
                check_id_shape(id).is_err(),
                "id {id:?} should be rejected"
            );
        }
        for id in ["com0", "com10", "lpt0", "console", "a", "0", "a-b-1"] {
            assert!(check_id_shape(id).is_ok(), "id {id:?} should be allowed");
        }
        assert!(check_id_shape(&"a".repeat(40)).is_ok());
        assert!(check_id_shape(&"a".repeat(41)).is_err());
        assert!(parse(&good("../x")).is_err());
        assert!(parse(&good("CON")).is_err());
    }

    #[test]
    fn rejects_reserved_ids_on_install_but_not_export() {
        for id in RESERVED_IDS {
            assert!(parse(&good(id)).unwrap_err().contains("built-in") || id == "system");
            assert!(parse(&good(id)).is_err());
        }
        let d = parse_theme_bytes(good("graphite").as_bytes(), true).unwrap();
        let dir = tmp("export");
        let out = export_theme_to(&d, &dir.join("graphite")).unwrap();
        assert!(out.ends_with("graphite.cbtheme"));
        assert!(out.exists());
    }

    #[test]
    fn tolerates_bom_and_rejects_oversize_and_bad_utf8() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(good("kapton").as_bytes());
        assert!(parse_theme_bytes(&b, false).is_ok());
        let big = format!("{}{}", good("kapton"), " ".repeat(65 * 1024));
        assert!(parse(&big).unwrap_err().contains("too large"));
        assert!(parse_theme_bytes(&[0xff, 0xfe, 0x00], false).unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn oversize_file_is_rejected_by_metadata_without_reading() {
        let dir = tmp("big");
        let p = dir.join("x.cbtheme");
        std::fs::write(&p, vec![b' '; 70 * 1024]).unwrap();
        assert!(read_theme_file(&p, false).unwrap_err().contains("too large"));
    }

    #[test]
    fn install_list_update_remove() {
        let src_dir = tmp("src");
        let dir = tmp("themes").join("sub");
        let src = src_dir.join("whatever.cbtheme");
        std::fs::write(&src, good("kapton")).unwrap();
        let def = install_theme_in(&dir, &src).unwrap();
        assert_eq!(def.id, "kapton");
        assert!(dir.join("kapton.cbtheme").exists());

        // Update by reinstalling the same id with a new name.
        std::fs::write(&src, good("kapton").replace("Kapton", "Kapton 2")).unwrap();
        install_theme_in(&dir, &src).unwrap();
        let list = list_themes_in(&dir);
        assert_eq!(list.themes.len(), 1);
        assert_eq!(list.themes[0].name, "Kapton 2");
        assert!(list.skipped.is_empty());
        // No temp files left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        remove_theme_in(&dir, "kapton").unwrap();
        assert!(list_themes_in(&dir).themes.is_empty());
        assert!(remove_theme_in(&dir, "kapton").unwrap_err().contains("not installed"));
    }

    #[test]
    fn remove_rejects_traversal_and_builtin() {
        let root = tmp("rm");
        let dir = root.join("themes");
        std::fs::create_dir_all(&dir).unwrap();
        let victim = root.join("x.cbtheme");
        std::fs::write(&victim, "keep").unwrap();
        for id in ["../x", "..\\x", "a/b", "CON", "nul", ""] {
            assert!(remove_theme_in(&dir, id).is_err(), "{id:?}");
        }
        assert!(victim.exists());
        assert!(remove_theme_in(&dir, "graphite").unwrap_err().contains("Built-in"));
    }

    #[test]
    fn reinstalling_the_file_already_in_the_folder_does_not_truncate_it() {
        let dir = tmp("same");
        std::fs::write(dir.join("kapton.cbtheme"), good("kapton")).unwrap();
        let before = std::fs::read(dir.join("kapton.cbtheme")).unwrap();
        let def = install_theme_in(&dir, &dir.join("kapton.cbtheme")).unwrap();
        assert_eq!(def.id, "kapton");
        assert_eq!(std::fs::read(dir.join("kapton.cbtheme")).unwrap(), before);
    }

    #[test]
    fn list_skips_and_reports_broken_and_misnamed_files() {
        let dir = tmp("list");
        std::fs::write(dir.join("ok.cbtheme"), good("ok")).unwrap();
        std::fs::write(dir.join("broken.cbtheme"), "{ nope").unwrap();
        std::fs::write(dir.join("misnamed.cbtheme"), good("other")).unwrap();
        std::fs::write(dir.join("bad-colour.cbtheme"), good("bad-colour").replace("#1a1206", "blue")).unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        std::fs::write(dir.join("huge.cbtheme"), vec![b' '; 70 * 1024]).unwrap();
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(good("bom").as_bytes());
        std::fs::write(dir.join("bom.cbtheme"), bom).unwrap();
        let list = list_themes_in(&dir);
        let ids: Vec<_> = list.themes.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["bom", "ok"]);
        let mut files: Vec<_> = list.skipped.iter().map(|s| s.file.as_str()).collect();
        files.sort();
        assert_eq!(files, ["bad-colour.cbtheme", "broken.cbtheme", "huge.cbtheme", "misnamed.cbtheme"]);
        let mis = list.skipped.iter().find(|s| s.file == "misnamed.cbtheme").unwrap();
        assert!(mis.reason.contains("other.cbtheme"));
    }

    #[test]
    fn list_of_missing_dir_is_empty() {
        let dir = tmp("none").join("nope");
        let list = list_themes_in(&dir);
        assert!(list.themes.is_empty() && list.skipped.is_empty());
    }

    #[test]
    fn install_rejects_missing_and_directory_sources() {
        let dir = tmp("inst");
        assert!(install_theme_in(&dir, &dir.join("nope.cbtheme")).unwrap_err().contains("does not exist"));
        assert!(install_theme_in(&dir, &dir).unwrap_err().contains("not a file"));
    }

    #[test]
    fn export_validates_and_appends_extension() {
        let dir = tmp("exp");
        let mut d = parse(&good("kapton")).unwrap();
        let out = export_theme_to(&d, &dir.join("mine")).unwrap();
        assert_eq!(out.file_name().unwrap(), "mine.cbtheme");
        assert_eq!(parse_theme_bytes(&std::fs::read(out).unwrap(), false).unwrap(), d);
        d.colors.accent = "red".into();
        assert!(export_theme_to(&d, &dir.join("bad.cbtheme")).is_err());
    }
}
