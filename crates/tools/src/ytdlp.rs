//! `yt-dlp` breaks whenever YouTube changes, so Oxitune keeps its own copy
//! current, independently of app releases.
//!
//! Each version is installed in its own directory and only used once it has run
//! successfully; the one in use is never overwritten.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{download, probe, verify};

const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/download";
const LATEST: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";

/// The Windows folder build starts about a second faster than the single file,
/// which unpacks itself on every run.
const ASSET: &str = if cfg!(windows) {
    "yt-dlp_win.zip"
} else if cfg!(target_os = "macos") {
    "yt-dlp_macos"
} else if cfg!(target_arch = "aarch64") {
    "yt-dlp_linux_aarch64"
} else {
    "yt-dlp_linux"
};

const PROGRAM: &str = if cfg!(windows) {
    "yt-dlp.exe"
} else {
    "yt-dlp"
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    pub version: String,
}

/// "2026.12.06" or "2026.12.06.1", comparable.
fn parse(version: &str) -> Option<Vec<u32>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

/// The newest copy installed under `root`.
pub fn managed(root: &Path) -> Option<Installed> {
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = entry.file_name().into_string().ok()?;
            let order = parse(&version)?;
            let path = entry.path().join(PROGRAM);
            path.is_file()
                .then_some((order, Installed { path, version }))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, installed)| installed)
}

/// The newest of the managed copy, one next to the app (`app_dir`) and the one
/// on `PATH`.
pub fn newest(root: &Path, app_dir: Option<&Path>) -> Option<Installed> {
    let external = |path: PathBuf| {
        let version = probe(&path, "--version")?;
        Some(Installed { path, version })
    };
    [
        managed(root),
        app_dir.and_then(|dir| external(dir.join(PROGRAM))),
        external(PathBuf::from("yt-dlp")),
    ]
    .into_iter()
    .flatten()
    // `max_by_key` keeps the last of equals; reversed, the managed copy wins.
    .rev()
    .max_by_key(|installed| parse(&installed.version))
}

/// Install the latest release under `root` if it is newer than `current`.
/// `Ok(None)` when there is nothing to do.
pub fn update(root: &Path, current: Option<&str>) -> Result<Option<Installed>, String> {
    let text = |err: &dyn std::fmt::Display| err.to_string();
    let latest: Value =
        serde_json::from_slice(&download(LATEST).map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let version = latest
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or("the release has no version")?;
    // Also guards the directory name taken from the network.
    let order = parse(version).ok_or_else(|| format!("unexpected version {version}"))?;
    if current.and_then(parse).is_some_and(|have| have >= order) {
        return Ok(None);
    }

    let url = |name: &str| format!("{RELEASES}/{version}/{name}");
    let sums = download(&url("SHA2-256SUMS")).map_err(|e| text(&e))?;
    let data = download(&url(ASSET)).map_err(|e| text(&e))?;
    verify(&data, &String::from_utf8_lossy(&sums), ASSET)?;

    let staging = root.join(format!("{version}.partial"));
    let _ = std::fs::remove_dir_all(&staging);
    let installed = unpack(&staging, &data)
        .map_err(|e| text(&e))
        .and_then(|()| {
            // It must run before it replaces a working one.
            match probe(&staging.join(PROGRAM), "--version") {
                Some(reported) if parse(&reported) == Some(order) => Ok(()),
                _ => Err("the downloaded yt-dlp does not run".to_owned()),
            }
        })
        .and_then(|()| {
            let target = root.join(version);
            let _ = std::fs::remove_dir_all(&target);
            std::fs::rename(&staging, &target).map_err(|e| text(&e))?;
            Ok(Installed {
                path: target.join(PROGRAM),
                version: version.to_owned(),
            })
        });
    if installed.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    installed.map(Some)
}

#[cfg(windows)]
fn unpack(dir: &Path, archive: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    zip::ZipArchive::new(std::io::Cursor::new(archive))
        .and_then(|mut zip| zip.extract(dir))
        .map_err(std::io::Error::other)
}

#[cfg(not(windows))]
fn unpack(dir: &Path, program: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(PROGRAM);
    std::fs::write(&path, program)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Remove superseded versions. Call while none of them is running.
pub fn prune(root: &Path) {
    let Some(keep) = managed(root) else {
        return;
    };
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.file_name().to_str() != Some(keep.version.as_str()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_install_and_drops_the_rest() {
        let root = std::env::temp_dir().join(format!("oxitune-ytdlp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for name in ["2026.01.31", "2026.12.06", "2027.01.01.partial", "junk"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join(PROGRAM), b"").unwrap();
        }
        // A directory without the program does not count.
        std::fs::create_dir_all(root.join("2028.01.01")).unwrap();
        assert_eq!(managed(&root).unwrap().version, "2026.12.06");
        prune(&root);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "requires network"]
    fn installs_the_latest_release() {
        let root = std::env::temp_dir().join("oxitune-ytdlp-live");
        let _ = std::fs::remove_dir_all(&root);
        let installed = update(&root, None).unwrap().unwrap();
        assert_eq!(managed(&root), Some(installed.clone()));
        assert_eq!(update(&root, Some(&installed.version)), Ok(None));
        std::fs::remove_dir_all(root).unwrap();
    }
}
