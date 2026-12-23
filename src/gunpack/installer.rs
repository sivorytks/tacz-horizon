//! Built-in automatic installer for the official TaCZ default gunpack (`tacz_default_gun`).
//!
//! Runs automatically inside `tacz.hmod` when `<instance>/tacz/` has no gunpacks yet:
//! 1. Checks local Modrinth / CurseForge / Downloads folders for an official TaCZ 1.2.0 `.jar`.
//! 2. Otherwise queries the official Modrinth API and downloads the TaCZ 1.2.0 NeoForge `.jar`
//!    to a temporary file (using platform `curl`, with PowerShell fallback on Windows).
//! 3. Atomically extracts `assets/tacz/custom/tacz_default_gun/` into `<instance>/tacz/tacz_default_gun/`
//!    with path-traversal protection and cleans up temporary files.

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Deserialize;

const PACK_PREFIX: &str = "assets/tacz/custom/tacz_default_gun/";
const PACK_MARKER: &str = "assets/tacz/custom/tacz_default_gun/gunpack.meta.json";
const MODRINTH_API_URL: &str = "https://api.modrinth.com/v2/project/SzzJttH8/version?loaders=%5B%22neoforge%22%5D&game_versions=%5B%221.21.1%22%5D";
const USER_AGENT: &str = "tacz-horizon/0.1.1 (https://github.com/sivorytks/tacz-horizon)";

static STARTUP_ATTEMPTED: AtomicBool = AtomicBool::new(false);
static INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static INSTALL_LOCK: Mutex<()> = Mutex::new(());

/// Result of an automatic or manual default-gunpack installation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// At least one gunpack is already present in `tacz_dir`.
    AlreadyPresent,
    /// Extracted `files` files into `tacz_default_gun` from `source_label`.
    Installed { files: usize, source_label: String },
}

/// Returns `true` if `tacz_dir` already contains an unpacked gunpack (`gunpack.meta.json`)
/// or a `.zip` gunpack archive.
pub fn has_any_gunpack(tacz_dir: &Path) -> bool {
    if tacz_dir
        .join("tacz_default_gun")
        .join("gunpack.meta.json")
        .is_file()
    {
        return true;
    }
    if tacz_dir
        .join("custom")
        .join("tacz_default_gun")
        .join("gunpack.meta.json")
        .is_file()
    {
        return true;
    }
    let Ok(entries) = fs::read_dir(tacz_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return true;
        }
        if path.is_dir() && path.join("gunpack.meta.json").is_file() {
            return true;
        }
    }
    false
}

/// Ensures the default gunpack is installed once per process when `tacz_dir` is empty
/// and `AUTO_DOWNLOAD_DEFAULT_PACK` is enabled.
///
/// Safe to call from both `sprite_source` (client startup, before atlas stitching)
/// and `TaczRuntime::load_once` (server startup): guarded by `STARTUP_ATTEMPTED` and `INSTALL_LOCK`.
pub fn ensure_default_pack_if_missing(tacz_dir: &Path) {
    if !crate::config::AUTO_DOWNLOAD_DEFAULT_PACK.get() {
        return;
    }
    if has_any_gunpack(tacz_dir) {
        return;
    }
    if STARTUP_ATTEMPTED.swap(true, Ordering::SeqCst) {
        return;
    }
    log::info!(
        "[tacz] No gunpacks found in '{}'; installing default tacz_default_gun pack...",
        tacz_dir.display()
    );
    match install_default_pack(tacz_dir, false) {
        Ok(InstallOutcome::AlreadyPresent) => {}
        Ok(InstallOutcome::Installed { files, source_label }) => {
            log::info!(
                "[tacz] Automatically installed tacz_default_gun ({files} files) from {source_label} into '{}'.",
                tacz_dir.display()
            );
        }
        Err(err) => {
            log::warn!(
                "[tacz] Automatic default gunpack install failed: {err}. You can retry with `/tacz download_default` or drop a gunpack .zip into '{}'.",
                tacz_dir.display()
            );
        }
    }
}

/// Spawns a non-blocking background installation for `/tacz download_default`.
/// Returns `false` if an installation is already running.
pub fn spawn_background_install(tacz_dir: PathBuf, on_done: impl FnOnce(Result<InstallOutcome, String>) + Send + 'static) -> bool {
    if INSTALL_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return false;
    }
    std::thread::Builder::new()
        .name("tacz-pack-installer".to_owned())
        .spawn(move || {
            let result = install_default_pack(&tacz_dir, false);
            INSTALL_IN_PROGRESS.store(false, Ordering::SeqCst);
            on_done(result);
        })
        .is_ok()
}

/// Installs `tacz_default_gun` into `tacz_dir` from a local TaCZ `.jar` or the official Modrinth API.
pub fn install_default_pack(tacz_dir: &Path, force: bool) -> Result<InstallOutcome, String> {
    let _guard = INSTALL_LOCK
        .lock()
        .map_err(|_| "installer lock poisoned".to_owned())?;

    if !force && has_any_gunpack(tacz_dir) {
        return Ok(InstallOutcome::AlreadyPresent);
    }

    let mut temp_jar: Option<PathBuf> = None;
    let (source_jar, source_label) = if let Some(local) = find_local_tacz_jar() {
        let label = format!("local JAR '{}'", local.display());
        (local, label)
    } else {
        let tmp = std::env::temp_dir().join(format!("tacz_default_install_{}.jar", std::process::id()));
        download_tacz_jar(&tmp)?;
        if !is_valid_tacz_jar(&tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "downloaded archive does not contain {PACK_MARKER}"
            ));
        }
        temp_jar = Some(tmp.clone());
        (tmp, "Modrinth (official TaCZ 1.2.0)".to_owned())
    };

    let result = extract_default_pack_from_jar(&source_jar, tacz_dir, force).map(|files| {
        InstallOutcome::Installed {
            files,
            source_label,
        }
    });

    if let Some(tmp) = temp_jar {
        let _ = fs::remove_file(tmp);
    }

    result
}

/// Returns `true` if `path` is a valid `.jar`/`.zip` containing `assets/tacz/custom/tacz_default_gun/gunpack.meta.json`.
pub fn is_valid_tacz_jar(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    archive.by_name(PACK_MARKER).is_ok()
}

/// Extracts `assets/tacz/custom/tacz_default_gun/*` from `jar_path` into `tacz_dir/tacz_default_gun` atomically.
pub fn extract_default_pack_from_jar(
    jar_path: &Path,
    tacz_dir: &Path,
    force: bool,
) -> Result<usize, String> {
    let dest_pack = tacz_dir.join("tacz_default_gun");
    if !force && dest_pack.join("gunpack.meta.json").is_file() {
        return Ok(0);
    }

    fs::create_dir_all(tacz_dir)
        .map_err(|e| format!("failed to create '{}': {e}", tacz_dir.display()))?;

    let staging = tacz_dir.join(format!("tacz_default_gun.tmp_{}", std::process::id()));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging)
        .map_err(|e| format!("failed to create staging dir '{}': {e}", staging.display()))?;

    let extract_res = (|| -> Result<usize, String> {
        let file = File::open(jar_path)
            .map_err(|e| format!("failed to open '{}': {e}", jar_path.display()))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| format!("invalid zip archive '{}': {e}", jar_path.display()))?;

        let mut extracted = 0usize;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("zip entry #{i} read error: {e}"))?;
            let raw_name = entry.name().to_owned();
            if !raw_name.starts_with(PACK_PREFIX) || raw_name.ends_with('/') {
                continue;
            }
            let rel = &raw_name[PACK_PREFIX.len()..];
            let safe_rel = sanitize_relative_path(rel)
                .ok_or_else(|| format!("refused unsafe archive entry: {raw_name}"))?;
            let out_path = staging.join(safe_rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create dir '{}': {e}", parent.display()))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("failed to create '{}': {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("failed to extract '{raw_name}': {e}"))?;
            extracted += 1;
        }

        if extracted == 0 {
            return Err(format!(
                "no files under '{PACK_PREFIX}' found in '{}'",
                jar_path.display()
            ));
        }
        Ok(extracted)
    })();

    let count = match extract_res {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    if dest_pack.exists() {
        fs::remove_dir_all(&dest_pack)
            .map_err(|e| format!("failed to replace '{}': {e}", dest_pack.display()))?;
    }
    if let Err(e) = fs::rename(&staging, &dest_pack) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!(
            "failed to move staging pack into '{}': {e}",
            dest_pack.display()
        ));
    }

    Ok(count)
}

fn sanitize_relative_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn find_local_tacz_jar() -> Option<PathBuf> {
    let mut dirs_to_scan: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let modrinth_profiles = PathBuf::from(&appdata).join("ModrinthApp").join("profiles");
            push_profile_mods_dirs(&modrinth_profiles, &mut dirs_to_scan);
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let cf_instances = PathBuf::from(&profile)
                .join("curseforge")
                .join("minecraft")
                .join("Instances");
            push_profile_mods_dirs(&cf_instances, &mut dirs_to_scan);
            dirs_to_scan.push(PathBuf::from(&profile).join("Downloads"));
        }
    }

    #[cfg(unix)]
    {
        if let Ok(home) = std::env::var("HOME") {
            let home_path = PathBuf::from(&home);
            push_profile_mods_dirs(
                &home_path.join(".local/share/ModrinthApp/profiles"),
                &mut dirs_to_scan,
            );
            push_profile_mods_dirs(
                &home_path.join("Library/Application Support/ModrinthApp/profiles"),
                &mut dirs_to_scan,
            );
            dirs_to_scan.push(home_path.join("Downloads"));
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    for dir in dirs_to_scan {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("tacz") && lower.ends_with(".jar") && is_valid_tacz_jar(&path) {
                candidates.push(path);
            }
        }
    }

    candidates
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains("1.2.0"))
        })
        .cloned()
        .or_else(|| candidates.into_iter().next())
}

fn push_profile_mods_dirs(profiles_root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(profiles_root) else {
        return;
    };
    for entry in entries.flatten() {
        let mods = entry.path().join("mods");
        if mods.is_dir() {
            out.push(mods);
        }
    }
}

#[derive(Deserialize)]
struct ModrinthVersion {
    version_number: String,
    #[serde(default)]
    files: Vec<ModrinthFile>,
}

#[derive(Deserialize)]
struct ModrinthFile {
    url: String,
    #[serde(default)]
    primary: bool,
}

fn select_modrinth_download_url(json_text: &str) -> Result<String, String> {
    let versions: Vec<ModrinthVersion> = serde_json::from_str(json_text)
        .map_err(|e| format!("failed to parse Modrinth API response: {e}"))?;
    let selected = versions
        .iter()
        .find(|v| v.version_number.starts_with("1.2.0"))
        .or_else(|| versions.first())
        .ok_or_else(|| "no TaCZ NeoForge 1.21.1 versions returned by Modrinth".to_owned())?;
    let file = selected
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| selected.files.first())
        .ok_or_else(|| format!("Modrinth version {} has no downloadable files", selected.version_number))?;
    Ok(file.url.clone())
}

fn configure_hidden_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

fn http_get_text(url: &str) -> Result<String, String> {
    let mut cmd = Command::new("curl");
    configure_hidden_window(&mut cmd);
    cmd.args([
        "-fsSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "30",
        "-A",
        USER_AGENT,
        url,
    ]);
    match cmd.output() {
        Ok(out) if out.status.success() => String::from_utf8(out.stdout)
            .map_err(|e| format!("non-UTF-8 Modrinth response: {e}")),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            #[cfg(windows)]
            {
                if let Ok(text) = powershell_get_text(url) {
                    return Ok(text);
                }
            }
            Err(format!("curl failed ({}): {}", out.status, stderr.trim()))
        }
        Err(e) => {
            #[cfg(windows)]
            {
                if let Ok(text) = powershell_get_text(url) {
                    return Ok(text);
                }
            }
            Err(format!("failed to invoke curl: {e}"))
        }
    }
}

fn http_download_file(url: &str, out_file: &Path) -> Result<(), String> {
    let mut cmd = Command::new("curl");
    configure_hidden_window(&mut cmd);
    cmd.args([
        "-fsSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "180",
        "-A",
        USER_AGENT,
        "-o",
    ])
    .arg(out_file)
    .arg(url);

    match cmd.output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            #[cfg(windows)]
            {
                if powershell_download_file(url, out_file).is_ok() {
                    return Ok(());
                }
            }
            Err(format!(
                "curl download failed ({}): {}",
                out.status,
                stderr.trim()
            ))
        }
        Err(e) => {
            #[cfg(windows)]
            {
                if powershell_download_file(url, out_file).is_ok() {
                    return Ok(());
                }
            }
            Err(format!("failed to invoke curl: {e}"))
        }
    }
}

#[cfg(windows)]
fn powershell_get_text(url: &str) -> Result<String, String> {
    let script = format!(
        "(Invoke-WebRequest -UseBasicParsing -Uri '{}' -Headers @{{'User-Agent'='{}'}} -TimeoutSec 30).Content",
        url.replace('\'', "''"),
        USER_AGENT
    );
    let mut cmd = Command::new("powershell");
    configure_hidden_window(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to invoke powershell: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "powershell GET failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("non-UTF-8 response: {e}"))
}

#[cfg(windows)]
fn powershell_download_file(url: &str, out_file: &Path) -> Result<(), String> {
    let out_str = out_file.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Invoke-WebRequest -UseBasicParsing -Uri '{}' -Headers @{{'User-Agent'='{}'}} -OutFile '{}' -TimeoutSec 180",
        url.replace('\'', "''"),
        USER_AGENT,
        out_str
    );
    let mut cmd = Command::new("powershell");
    configure_hidden_window(&mut cmd);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to invoke powershell: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "powershell download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn download_tacz_jar(out_file: &Path) -> Result<(), String> {
    let body = http_get_text(MODRINTH_API_URL)?;
    let url = select_modrinth_download_url(&body)?;
    http_download_file(&url, out_file)
}

#[cfg(test)]
pub(crate) fn ref_tacz_dir() -> Option<PathBuf> {
    if let Ok(override_dir) = std::env::var("TACZ_REF_DIR") {
        let p = PathBuf::from(override_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let p = PathBuf::from(appdata)
            .join("ModrinthApp")
            .join("profiles")
            .join("NeoForge 1.21.1")
            .join("tacz");
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn make_synthetic_jar(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for (name, bytes) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn selects_120_primary_url_from_modrinth_json() {
        let sample = r#"[
            {"version_number":"1.1.5","files":[{"url":"https://cdn.example/old.jar","primary":true}]},
            {"version_number":"1.2.0-hotfix2","files":[
                {"url":"https://cdn.example/sources.jar","primary":false},
                {"url":"https://cdn.example/tacz-1.2.0-hotfix2.jar","primary":true}
            ]}
        ]"#;
        let url = select_modrinth_download_url(sample).unwrap();
        assert_eq!(url, "https://cdn.example/tacz-1.2.0-hotfix2.jar");
    }

    #[test]
    fn extracts_default_pack_atomically_and_blocks_zip_slip() {
        let base = std::env::temp_dir().join(format!("tacz_inst_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let good_jar = base.join("tacz-1.2.0.jar");
        make_synthetic_jar(
            &good_jar,
            &[
                (PACK_MARKER, br#"{"namespace":"tacz"}"#),
                (
                    "assets/tacz/custom/tacz_default_gun/data/tacz/index/guns/ak47.json",
                    br#"{"name":"ak47"}"#,
                ),
                ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n"),
            ],
        );

        assert!(is_valid_tacz_jar(&good_jar));
        let tacz_dir = base.join("tacz");
        assert!(!has_any_gunpack(&tacz_dir));

        let n = extract_default_pack_from_jar(&good_jar, &tacz_dir, false).unwrap();
        assert_eq!(n, 2);
        assert!(has_any_gunpack(&tacz_dir));
        assert!(tacz_dir.join("tacz_default_gun/gunpack.meta.json").is_file());
        assert!(tacz_dir.join("tacz_default_gun/data/tacz/index/guns/ak47.json").is_file());
        assert!(!tacz_dir.join("tacz_default_gun/META-INF").exists());

        // Second non-forced call is a fast no-op.
        assert_eq!(extract_default_pack_from_jar(&good_jar, &tacz_dir, false).unwrap(), 0);

        // Zip-slip entry must be rejected and leave staging cleaned up.
        let bad_jar = base.join("evil.jar");
        make_synthetic_jar(
            &bad_jar,
            &[
                (PACK_MARKER, br#"{"namespace":"tacz"}"#),
                ("assets/tacz/custom/tacz_default_gun/../../pwned.txt", b"nope"),
            ],
        );
        let bad_dir = base.join("tacz_bad");
        assert!(extract_default_pack_from_jar(&bad_jar, &bad_dir, true).is_err());
        assert!(!base.join("pwned.txt").exists());

        let _ = fs::remove_dir_all(&base);
    }
}
