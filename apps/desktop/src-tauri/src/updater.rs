//! Checks GitHub Releases for desktop builds, downloads and verifies the one for this kind of
//! installation, and opens release pages. `install` puts a downloaded build in place.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

pub const RELEASES_PAGE_URL: &str = "https://github.com/max071985/cb-analyzer/releases";
pub const RELEASES_URL_PREFIX: &str = "https://github.com/max071985/cb-analyzer/releases/";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/max071985/cb-analyzer/releases/latest";
const RELEASE_LIST_API: &str =
    "https://api.github.com/repos/max071985/cb-analyzer/releases?per_page=30";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_NOTES_CHARS: usize = 4000;
const REQUEST_TIMEOUT_SECS: u64 = 10;
/// How long a download may stand still. The whole of it may take as long as it needs.
const STALL_TIMEOUT_SECS: u64 = 30;
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

/// How this copy got onto the computer, which decides what can replace it in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// Unzipped, with its data next to it.
    Portable,
    /// The setup program, for one user.
    Setup,
    /// The MSI package, for the whole computer.
    Msi,
    /// A development build or a system without in-place updates: only links are offered.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    UpToDate,
    UpdateAvailable,
    NoReleases,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateCheckResult {
    pub status: UpdateStatus,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_name: Option<String>,
    pub release_url: Option<String>,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    /// The app can replace itself with this version.
    pub installable: bool,
    pub published_at: Option<String>,
    pub notes: Option<String>,
}

/// A published version the user can go back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseEntry {
    pub version: String,
    /// The version that is running.
    pub current: bool,
    pub release_url: String,
    /// Missing when the release has nothing that suits this kind of installation.
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    /// The app can replace itself with this version.
    pub installable: bool,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    /// `sha256:<hex>`, computed by GitHub when the file was uploaded.
    #[serde(default)]
    pub digest: Option<String>,
}

/// A build that can be downloaded and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub version: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

/// Returns the absolute path to a program in `%SystemRoot%\System32` on Windows so callers
/// never rely on untrusted `CreateProcessW` search paths.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn system32_path(program: &str) -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    root.join("System32").join(program)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn system_rundll32_path() -> std::path::PathBuf {
    system32_path("rundll32.exe")
}

fn percent_decode_strict(seg: &str) -> Option<String> {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Validates that a URL points strictly to this repository's GitHub Releases pages or assets.
pub fn is_allowed_release_url(url: &str) -> bool {
    if url.len() > 512
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '\'' | '\\' | '?' | '#'))
    {
        return false;
    }
    if url == RELEASES_PAGE_URL {
        return true;
    }
    let Some(suffix) = url.strip_prefix(RELEASES_URL_PREFIX) else {
        return false;
    };
    if suffix.is_empty() {
        return false;
    }
    let mut parts = suffix.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    if !matches!(first, "tag" | "download" | "latest") {
        return false;
    }
    let mut has_rest = false;
    for seg in parts {
        if seg.is_empty() {
            return false;
        }
        has_rest = true;
        let Some(decoded) = percent_decode_strict(seg) else {
            return false;
        };
        if decoded == "."
            || decoded == ".."
            || decoded.contains("..")
            || decoded.chars().any(|c| c == '/' || c == '\\' || c.is_control())
        {
            return false;
        }
    }
    has_rest || first == "latest"
}

/// Parses a version string or Git tag (`v0.2.0`, `0.2.0`, `0.2`, etc.) into a SemVer `Version`.
pub fn parse_version(raw: &str) -> Option<semver::Version> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if let Ok(v) = semver::Version::parse(stripped) {
        return Some(v);
    }
    let parts: Vec<&str> = stripped.split('.').collect();
    if parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return semver::Version::parse(&format!("{stripped}.0")).ok();
    }
    None
}

/// Picks the best verified installer asset for `target_os`.
pub fn pick_best_asset<'a>(assets: &'a [GitHubAsset], target_os: &str) -> Option<&'a GitHubAsset> {
    let priorities: &[&str] = match target_os {
        "windows" => &["-setup.exe", ".msi", ".exe", ".zip"],
        "macos" => &[".dmg", ".app.tar.gz", ".zip"],
        _ => &[".appimage", ".deb", ".rpm", ".tar.gz"],
    };
    priorities.iter().find_map(|suffix| find_asset(assets, suffix))
}

fn find_asset<'a>(assets: &'a [GitHubAsset], suffix: &str) -> Option<&'a GitHubAsset> {
    assets.iter().find(|a| {
        a.name.to_ascii_lowercase().ends_with(suffix)
            && is_allowed_release_url(&a.browser_download_url)
    })
}

/// The SHA-256 GitHub gives for an asset, in lower case.
fn asset_sha256(asset: &GitHubAsset) -> Option<String> {
    let hex = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

/// Only a build of the same kind can replace this copy, and only one whose contents can be checked.
fn is_installable(asset: Option<&GitHubAsset>, kind: InstallKind) -> bool {
    kind != InstallKind::Unknown
        && asset.is_some_and(|a| {
            asset_sha256(a).is_some() && (1..=MAX_PACKAGE_BYTES).contains(&a.size)
        })
}

fn truncate_notes(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(MAX_NOTES_CHARS).collect();
    if chars.next().is_some() {
        Some(format!("{head}…"))
    } else {
        Some(head)
    }
}

/// The download for this kind of installation, or nothing (the release page is still offered).
/// Kinds are never mixed: the setup program run over an MSI installation, for example, would
/// leave two copies of the app.
pub fn pick_asset_for<'a>(
    assets: &'a [GitHubAsset],
    target_os: &str,
    kind: InstallKind,
) -> Option<&'a GitHubAsset> {
    match kind {
        InstallKind::Portable => find_asset(assets, "portable.zip"),
        InstallKind::Setup => find_asset(assets, "-setup.exe"),
        InstallKind::Msi => find_asset(assets, ".msi"),
        InstallKind::Unknown => pick_best_asset(assets, target_os),
    }
}

/// Parses a GitHub Releases `/latest` JSON payload and compares it against `current_version`.
pub fn parse_github_release(
    body: &[u8],
    current_version: &str,
    target_os: &str,
) -> Result<UpdateCheckResult, String> {
    parse_github_release_for(body, current_version, target_os, InstallKind::Unknown)
}

/// Like [`parse_github_release`], for a known kind of installation.
pub fn parse_github_release_for(
    body: &[u8],
    current_version: &str,
    target_os: &str,
    kind: InstallKind,
) -> Result<UpdateCheckResult, String> {
    let rel: GitHubRelease =
        serde_json::from_slice(body).map_err(|e| format!("Invalid GitHub release data: {e}"))?;

    if rel.draft || rel.prerelease {
        return Ok(UpdateCheckResult {
            status: UpdateStatus::NoReleases,
            current_version: current_version.to_string(),
            latest_version: None,
            release_name: None,
            release_url: Some(RELEASES_PAGE_URL.to_string()),
            download_url: None,
            asset_name: None,
            installable: false,
            published_at: None,
            notes: None,
        });
    }

    let current_ver = parse_version(current_version)
        .ok_or_else(|| format!("Invalid current version: {current_version}"))?;
    let latest_ver = parse_version(&rel.tag_name)
        .ok_or_else(|| format!("Unrecognized release tag: {}", rel.tag_name))?;

    // Build metadata alone does not make a release newer.
    let status = if latest_ver.cmp_precedence(&current_ver).is_gt() {
        UpdateStatus::UpdateAvailable
    } else {
        UpdateStatus::UpToDate
    };

    let release_url = if is_allowed_release_url(&rel.html_url) {
        rel.html_url
    } else {
        RELEASES_PAGE_URL.to_string()
    };

    let asset = pick_asset_for(&rel.assets, target_os, kind);

    let release_name = rel
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(UpdateCheckResult {
        status,
        current_version: current_ver.to_string(),
        latest_version: Some(latest_ver.to_string()),
        release_name,
        release_url: Some(release_url),
        download_url: asset.map(|a| a.browser_download_url.clone()),
        asset_name: asset.map(|a| a.name.clone()),
        installable: is_installable(asset, kind),
        published_at: rel.published_at.filter(|s| !s.trim().is_empty()),
        notes: rel.body.as_deref().and_then(truncate_notes),
    })
}

/// The running version and those before it, newest first. Newer ones are left to the update
/// check; drafts, prereleases and tags that are not versions are skipped.
pub fn parse_release_list(
    body: &[u8],
    current_version: &str,
    target_os: &str,
    kind: InstallKind,
) -> Result<Vec<ReleaseEntry>, String> {
    let releases: Vec<GitHubRelease> =
        serde_json::from_slice(body).map_err(|e| format!("Invalid GitHub release data: {e}"))?;
    let current = parse_version(current_version)
        .ok_or_else(|| format!("Invalid current version: {current_version}"))?;
    let mut found: Vec<(semver::Version, GitHubRelease)> = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| Some((parse_version(&r.tag_name)?, r)))
        .filter(|(v, _)| v.cmp_precedence(&current).is_le())
        .collect();
    found.sort_by(|(a, _), (b, _)| b.cmp(a));
    Ok(found
        .into_iter()
        .map(|(version, r)| {
            let asset = pick_asset_for(&r.assets, target_os, kind);
            ReleaseEntry {
                current: version.cmp_precedence(&current).is_eq(),
                version: version.to_string(),
                release_url: if is_allowed_release_url(&r.html_url) {
                    r.html_url
                } else {
                    RELEASES_PAGE_URL.to_string()
                },
                download_url: asset.map(|a| a.browser_download_url.clone()),
                asset_name: asset.map(|a| a.name.clone()),
                installable: is_installable(asset, kind),
                published_at: r.published_at.filter(|s| !s.trim().is_empty()),
            }
        })
        .collect())
}

/// Published versions up to the running one, for going back after a bad update.
pub async fn list_releases(
    current_version: &str,
    kind: InstallKind,
) -> Result<Vec<ReleaseEntry>, String> {
    match fetch_github(RELEASE_LIST_API, current_version, MAX_LIST_BYTES).await? {
        Some(body) => parse_release_list(&body, current_version, std::env::consts::OS, kind),
        None => Ok(Vec::new()),
    }
}

/// Queries GitHub Releases `/latest` with strict timeouts and bounded response size.
pub async fn check_latest_release(current_version: &str) -> Result<UpdateCheckResult, String> {
    check_latest_release_for(current_version, InstallKind::Unknown).await
}

/// Like [`check_latest_release`], offering the download that suits this kind of installation.
pub async fn check_latest_release_for(
    current_version: &str,
    kind: InstallKind,
) -> Result<UpdateCheckResult, String> {
    match fetch_github(LATEST_RELEASE_API, current_version, MAX_RESPONSE_BYTES).await? {
        Some(body) => {
            parse_github_release_for(&body, current_version, std::env::consts::OS, kind)
        }
        None => Ok(UpdateCheckResult {
            status: UpdateStatus::NoReleases,
            current_version: current_version.to_string(),
            latest_version: None,
            release_name: None,
            release_url: Some(RELEASES_PAGE_URL.to_string()),
            download_url: None,
            asset_name: None,
            installable: false,
            published_at: None,
            notes: None,
        }),
    }
}

/// The body of a GitHub API answer, or `None` when GitHub says there is nothing there.
async fn fetch_github(
    url: &str,
    current_version: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, String> {
    let timeout = Duration::from_secs(REQUEST_TIMEOUT_SECS);
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .build()
        .map_err(|e| format!("Could not initialize HTTP client: {e}"))?;

    let mut resp = client
        .get(url)
        .header("User-Agent", format!("cb-analyzer/{current_version}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|_| "Could not reach GitHub. Check your internet connection and try again.".to_string())?;

    let status = resp.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return Err("GitHub API rate limit reached. Try again later.".into());
    }
    if !status.is_success() {
        return Err(format!("GitHub returned HTTP {}.", status.as_u16()));
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Could not read GitHub response.".to_string())?
    {
        if buf.len() + chunk.len() > max_bytes {
            return Err("GitHub release response is too large.".into());
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(Some(buf))
}

/// The build of `version` that can replace a copy of this `kind`.
pub fn parse_package(body: &[u8], version: &str, kind: InstallKind) -> Result<Package, String> {
    let releases: Vec<GitHubRelease> =
        serde_json::from_slice(body).map_err(|e| format!("Invalid GitHub release data: {e}"))?;
    let wanted =
        parse_version(version).ok_or_else(|| format!("Invalid version: {version}"))?;
    let release = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .find(|r| parse_version(&r.tag_name).is_some_and(|v| v.cmp_precedence(&wanted).is_eq()))
        .ok_or_else(|| format!("Version {version} was not found on GitHub."))?;
    pick_asset_for(&release.assets, std::env::consts::OS, kind)
        .filter(|a| is_installable(Some(a), kind))
        .and_then(|a| {
            Some(Package {
                version: wanted.to_string(),
                name: a.name.clone(),
                url: a.browser_download_url.clone(),
                size: a.size,
                sha256: asset_sha256(a)?,
            })
        })
        .ok_or_else(|| format!("Version {version} cannot be installed from inside the app."))
}

/// Looks up a version again just before downloading it: the web view names only the version.
pub async fn find_package(
    current_version: &str,
    version: &str,
    kind: InstallKind,
) -> Result<Package, String> {
    match fetch_github(RELEASE_LIST_API, current_version, MAX_LIST_BYTES).await? {
        Some(body) => parse_package(&body, version, kind),
        None => Err(format!("Version {version} was not found on GitHub.")),
    }
}

pub const CANCELLED: &str = "cancelled";
const DAMAGED: &str = "The download is damaged. Try again.";
const INTERRUPTED: &str =
    "The download was interrupted. Check your internet connection and try again.";

/// Downloads `package` to `target` and checks it against GitHub's SHA-256. On any error the file
/// is removed. `progress` gets the bytes received; returning false cancels.
pub async fn download_package(
    package: &Package,
    target: &Path,
    current_version: &str,
    progress: impl FnMut(u64) -> bool,
) -> Result<(), String> {
    let result = receive_package(package, target, current_version, progress).await;
    if result.is_err() {
        let _ = std::fs::remove_file(target);
    }
    result
}

async fn receive_package(
    package: &Package,
    target: &Path,
    current_version: &str,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(), String> {
    if !is_allowed_release_url(&package.url) {
        return Err("Untrusted release URL.".into());
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .read_timeout(Duration::from_secs(STALL_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("Could not initialize HTTP client: {e}"))?;
    let mut resp = client
        .get(&package.url)
        .header("User-Agent", format!("cb-analyzer/{current_version}"))
        .send()
        .await
        .map_err(|_| INTERRUPTED.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("GitHub returned HTTP {}.", resp.status().as_u16()));
    }
    let save_failed = |e: std::io::Error| format!("Could not save the download: {e}");
    let mut file = std::fs::File::create(target).map_err(save_failed)?;
    let mut hash = Sha256::new();
    let mut received = 0u64;
    if !progress(0) {
        return Err(CANCELLED.into());
    }
    while let Some(chunk) = resp.chunk().await.map_err(|_| INTERRUPTED.to_string())? {
        received += chunk.len() as u64;
        if received > package.size {
            return Err(DAMAGED.into());
        }
        file.write_all(&chunk).map_err(save_failed)?;
        hash.update(&chunk);
        if !progress(received) {
            return Err(CANCELLED.into());
        }
    }
    file.sync_all().map_err(save_failed)?;
    if received != package.size || hex(&hash.finalize()) != package.sha256 {
        return Err(DAMAGED.into());
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether the file at `path` still is what was downloaded.
pub fn verify_file(path: &Path, sha256: &str) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Could not read the download: {e}"))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match std::io::Read::read(&mut file, &mut buf) {
            Ok(0) => break,
            Ok(n) => hash.update(&buf[..n]),
            Err(e) => return Err(format!("Could not read the download: {e}")),
        }
    }
    if hex(&hash.finalize()) == sha256 { Ok(()) } else { Err(DAMAGED.into()) }
}

/// Opens a validated release or installer URL in the user's default browser.
pub fn open_release_url(url: &str) -> Result<(), String> {
    if !is_allowed_release_url(url) {
        return Err("Untrusted release URL.".into());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(system_rundll32_path())
            .creation_flags(CREATE_NO_WINDOW)
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions_with_and_without_v_and_two_part_tags() {
        assert_eq!(parse_version("v0.2.0"), Some(semver::Version::new(0, 2, 0)));
        assert_eq!(parse_version("0.2.0"), Some(semver::Version::new(0, 2, 0)));
        assert_eq!(
            parse_version("V1.0.0-rc.1").map(|v| v.to_string()),
            Some("1.0.0-rc.1".into())
        );
        assert_eq!(parse_version("0.2"), Some(semver::Version::new(0, 2, 0)));
        assert_eq!(parse_version("not-a-version"), None);
    }

    #[test]
    fn validates_only_repo_release_urls() {
        assert!(is_allowed_release_url(RELEASES_PAGE_URL));
        assert!(is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0"
        ));
        assert!(is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/download/v0.2.0/CB.Analyzer_0.2.0_x64-setup.exe"
        ));

        assert!(!is_allowed_release_url(
            "https://github.com/other/repo/releases/tag/v0.2.0"
        ));
        assert!(!is_allowed_release_url("javascript:alert(1)"));
        assert!(!is_allowed_release_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0 & calc"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/../settings"
        ));
        assert!(is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/download/v0.2.0/CB%20Analyzer_0.2.0_x64-setup.exe"
        ));
        assert!(is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/latest"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/%2e%2e/%2e%2e/other/repo"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/%2E%2E/settings"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0%2fevil"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0?foo=bar"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0#frag"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases//tag/v0.2.0"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/max071985/cb-analyzer/releases/other/foo"
        ));
        #[cfg(target_os = "windows")]
        {
            let p = system_rundll32_path();
            assert!(p.is_absolute(), "expected absolute rundll32 path: {p:?}");
            assert!(
                p.ends_with(r"System32\rundll32.exe"),
                "unexpected rundll32 path: {p:?}"
            );
        }
    }

    #[test]
    fn parses_update_available_and_prefers_windows_setup_exe() {
        let json = serde_json::json!({
            "tag_name": "v0.2.0",
            "name": "CB Analyzer 0.2.0",
            "html_url": "https://github.com/max071985/cb-analyzer/releases/tag/v0.2.0",
            "published_at": "2026-12-09T12:00:00Z",
            "body": "  Added update checker.  ",
            "assets": [
                {
                    "name": "CB Analyzer_0.2.0_x64_en-US.msi",
                    "browser_download_url": "https://github.com/max071985/cb-analyzer/releases/download/v0.2.0/CB.Analyzer_0.2.0_x64_en-US.msi"
                },
                {
                    "name": "CB Analyzer_0.2.0_x64-setup.exe",
                    "browser_download_url": "https://github.com/max071985/cb-analyzer/releases/download/v0.2.0/CB.Analyzer_0.2.0_x64-setup.exe"
                }
            ]
        });
        let res = parse_github_release(json.to_string().as_bytes(), "0.1.0", "windows").unwrap();
        assert_eq!(res.status, UpdateStatus::UpdateAvailable);
        assert_eq!(res.current_version, "0.1.0");
        assert_eq!(res.latest_version.as_deref(), Some("0.2.0"));
        assert_eq!(res.asset_name.as_deref(), Some("CB Analyzer_0.2.0_x64-setup.exe"));
        assert_eq!(res.notes.as_deref(), Some("Added update checker."));
    }

    #[test]
    fn parses_up_to_date_ignores_untrusted_assets_and_truncates_notes() {
        let long_notes = "a".repeat(MAX_NOTES_CHARS + 50);
        let json = serde_json::json!({
            "tag_name": "v0.1.0",
            "html_url": "https://evil.example/phish",
            "body": long_notes,
            "assets": [
                {
                    "name": "CB Analyzer_0.1.0_x64-setup.exe",
                    "browser_download_url": "https://evil.example/malware-setup.exe"
                }
            ]
        });
        let res = parse_github_release(json.to_string().as_bytes(), "0.2.0", "windows").unwrap();
        assert_eq!(res.status, UpdateStatus::UpToDate);
        assert_eq!(res.release_url.as_deref(), Some(RELEASES_PAGE_URL));
        assert_eq!(res.download_url, None);
        assert_eq!(res.asset_name, None);
        let notes = res.notes.unwrap();
        assert_eq!(notes.chars().count(), MAX_NOTES_CHARS + 1);
        assert!(notes.ends_with('…'));
    }
}

#[cfg(test)]
mod install_kind_tests {
    use super::*;

    const BASE: &str = "https://github.com/max071985/cb-analyzer/releases/download/v0.3.1/";

    fn release(tag: &str, names: &[&str]) -> Vec<u8> {
        let assets: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({ "name": n, "browser_download_url": format!("{BASE}{n}") }))
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "html_url": "https://github.com/max071985/cb-analyzer/releases/tag/v0.3.1",
            "assets": assets,
        })
        .to_string()
        .into_bytes()
    }

    const ALL: [&str; 3] = [
        "CB.Analyzer_0.3.1_x64-setup.exe",
        "CB.Analyzer_0.3.1_x64_en-US.msi",
        "CB-Analyzer_0.3.1_x64-portable.zip",
    ];

    #[test]
    fn build_metadata_alone_is_not_an_update() {
        let res = parse_github_release(&release("v0.3.1+2", &ALL), "0.3.1", "windows").unwrap();
        assert_eq!(res.status, UpdateStatus::UpToDate);
        let res = parse_github_release(&release("v0.3.1+2", &ALL), "0.3.1+1", "windows").unwrap();
        assert_eq!(res.status, UpdateStatus::UpToDate);
        let res = parse_github_release(&release("v0.3.2+1", &ALL), "0.3.1+9", "windows").unwrap();
        assert_eq!(res.status, UpdateStatus::UpdateAvailable);
    }

    #[test]
    fn portable_copy_is_offered_the_portable_archive() {
        let res = parse_github_release_for(&release("v0.3.1", &ALL), "0.3.0", "windows", InstallKind::Portable).unwrap();
        assert_eq!(res.asset_name.as_deref(), Some("CB-Analyzer_0.3.1_x64-portable.zip"));
        assert_eq!(
            res.download_url,
            Some(format!("{BASE}CB-Analyzer_0.3.1_x64-portable.zip"))
        );
    }

    #[test]
    fn portable_copy_is_never_offered_an_installer() {
        let body = release("v0.3.1", &["CB.Analyzer_0.3.1_x64-setup.exe", "sources.zip"]);
        let res = parse_github_release_for(&body, "0.3.0", "windows", InstallKind::Portable).unwrap();
        assert_eq!(res.status, UpdateStatus::UpdateAvailable);
        assert_eq!(res.asset_name, None);
        assert_eq!(res.download_url, None);
        assert!(res.release_url.is_some());
    }

    fn list(kind: InstallKind) -> Vec<ReleaseEntry> {
        let rel = |tag: &str, extra: serde_json::Value| {
            let v = tag.trim_start_matches('v');
            let base = format!("https://github.com/max071985/cb-analyzer/releases/download/{tag}/");
            let assets = [format!("CB.Analyzer_{v}_x64-setup.exe"), format!("CB-Analyzer_{v}_x64-portable.zip")]
                .map(|n| serde_json::json!({ "name": n, "browser_download_url": format!("{base}{n}") }));
            let mut r = serde_json::json!({
                "tag_name": tag,
                "html_url": format!("https://github.com/max071985/cb-analyzer/releases/tag/{tag}"),
                "published_at": "2026-12-09T12:00:00Z",
                "assets": assets,
            });
            r.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            r
        };
        let none = || serde_json::json!({});
        let body = serde_json::json!([
            rel("v0.2.0", none()),
            rel("v0.10.0", none()),
            rel("v0.9.0", serde_json::json!({ "html_url": "https://evil.example/", "assets": [
                { "name": "CB-setup.exe", "browser_download_url": "https://evil.example/CB-setup.exe" }
            ] })),
            rel("v0.11.0", none()),
            rel("v0.8.0", serde_json::json!({ "prerelease": true })),
            rel("v0.7.0", serde_json::json!({ "draft": true })),
            rel("nightly", none()),
        ]);
        parse_release_list(body.to_string().as_bytes(), "0.10.0", "windows", kind).unwrap()
    }

    #[test]
    fn earlier_versions_are_listed_newest_first() {
        let l = list(InstallKind::Setup);
        let versions: Vec<_> = l.iter().map(|r| (r.version.as_str(), r.current)).collect();
        assert_eq!(versions, [("0.10.0", true), ("0.9.0", false), ("0.2.0", false)]);
        assert_eq!(l[2].asset_name.as_deref(), Some("CB.Analyzer_0.2.0_x64-setup.exe"));
    }

    #[test]
    fn earlier_versions_offer_only_trusted_files_for_this_kind_of_copy() {
        let l = list(InstallKind::Portable);
        assert_eq!(l[2].asset_name.as_deref(), Some("CB-Analyzer_0.2.0_x64-portable.zip"));
        assert_eq!(l[1].download_url, None);
        assert_eq!(l[1].release_url, RELEASES_PAGE_URL);
    }

    #[test]
    fn installed_copy_still_gets_the_setup_program() {
        let res = parse_github_release_for(&release("v0.3.1", &ALL), "0.3.0", "windows", InstallKind::Setup).unwrap();
        assert_eq!(res.asset_name.as_deref(), Some("CB.Analyzer_0.3.1_x64-setup.exe"));
    }

    fn with_digest(names: &[&str], digest: &str) -> Vec<u8> {
        let assets: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({
                "name": n, "browser_download_url": format!("{BASE}{n}"), "size": 10, "digest": digest
            }))
            .collect();
        serde_json::json!([{ "tag_name": "v0.3.1", "html_url": "", "assets": assets }])
            .to_string()
            .into_bytes()
    }

    #[test]
    fn each_kind_of_copy_is_replaced_only_by_its_own_kind() {
        let digest = format!("sha256:{}", "Ab".repeat(32));
        for (kind, name) in [
            (InstallKind::Setup, ALL[0]),
            (InstallKind::Msi, ALL[1]),
            (InstallKind::Portable, ALL[2]),
        ] {
            let p = parse_package(&with_digest(&ALL, &digest), "0.3.1", kind).unwrap();
            assert_eq!((p.name.as_str(), p.sha256), (name, "ab".repeat(32)));
            let others: Vec<_> = ALL.into_iter().filter(|n| *n != name).collect();
            assert!(parse_package(&with_digest(&others, &digest), "0.3.1", kind).is_err());
        }
        assert!(parse_package(&with_digest(&ALL, &digest), "0.3.1", InstallKind::Unknown).is_err());
        assert!(parse_package(&with_digest(&ALL, &digest), "0.3.2", InstallKind::Setup).is_err());
    }

    #[test]
    fn a_build_that_cannot_be_checked_is_not_installable() {
        for digest in ["", "md5:00", "sha256:12", &format!("sha256:{}", "zz".repeat(32))] {
            assert!(parse_package(&with_digest(&ALL, digest), "0.3.1", InstallKind::Setup).is_err());
        }
        let res = parse_github_release_for(&release("v0.3.1", &ALL), "0.3.0", "windows", InstallKind::Setup).unwrap();
        assert!(!res.installable && res.download_url.is_some());
    }
}
