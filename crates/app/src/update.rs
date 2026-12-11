//! Self-update from GitHub releases: find a newer one, download its bare
//! executable, check it against `SHA256SUMS` and swap it in.
//!
//! shortcut: the checksum comes from the same release as the file, so it
//! catches damaged downloads but not a hijacked account; sign the releases and
//! verify the signature here before that matters.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/devyen204/oxitune/releases/latest";
/// Started by an update: the outgoing instance may still hold its port.
pub const RESTARTED: &str = "--restarted";
const MAX_SIZE: u64 = 200 * 1024 * 1024;

/// The release asset that replaces this executable, where one is published.
const ASSET: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("oxitune-windows-x64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("oxitune-linux-x64")
} else {
    None
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    binary_url: String,
    sums_url: String,
}

/// A newer release than the running one, if there is any.
pub fn check() -> Result<Option<Release>, String> {
    let Some(asset) = ASSET else {
        return Ok(None);
    };
    match get(LATEST) {
        Ok(body) => {
            let value: Value = serde_json::from_slice(&body).map_err(|err| err.to_string())?;
            Ok(parse_release(&value, env!("CARGO_PKG_VERSION"), asset))
        }
        // Nothing has been released yet.
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

/// Download, verify and replace the running executable; returns its path.
pub fn install(release: &Release) -> Result<PathBuf, String> {
    let asset = ASSET.ok_or("no build is published for this system")?;
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let sums = get(&release.sums_url).map_err(|err| err.to_string())?;
    let binary = get(&release.binary_url).map_err(|err| err.to_string())?;
    verify(&binary, &String::from_utf8_lossy(&sums), asset)?;
    replace(&exe, &binary).map_err(|err| format!("could not replace the program: {err}"))?;
    Ok(exe)
}

pub fn restart(exe: &Path) -> std::io::Result<()> {
    Command::new(exe).arg(RESTARTED).spawn().map(drop)
}

/// Remove what the last update left behind (still in use at the time).
pub fn remove_leftover() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
}

fn get(url: &str) -> Result<Vec<u8>, ureq::Error> {
    ureq::get(url)
        .header("User-Agent", "oxitune-updater")
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_SIZE)
        .read_to_vec()
}

/// "v1.2.3" or "1.2.3".
fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut next = || parts.next()?.parse().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

fn parse_release(value: &Value, current: &str, asset: &str) -> Option<Release> {
    let tag = value.get("tag_name")?.as_str()?;
    if version(tag)? <= version(current)? {
        return None;
    }
    let url = |name: &str| {
        value
            .get("assets")?
            .as_array()?
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))?
            .get("browser_download_url")?
            .as_str()
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned)
    };
    Some(Release {
        version: tag.trim_start_matches('v').to_owned(),
        binary_url: url(asset)?,
        sums_url: url("SHA256SUMS")?,
    })
}

/// `sums` holds `sha256sum` lines: "<hex>  <name>".
fn verify(binary: &[u8], sums: &str, name: &str) -> Result<(), String> {
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim_start().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_lowercase())
        .ok_or_else(|| format!("SHA256SUMS does not list {name}"))?;
    let actual: String = Sha256::digest(binary)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual == expected {
        Ok(())
    } else {
        Err("the download does not match its checksum".to_owned())
    }
}

/// A running executable cannot be overwritten, but it can be renamed away.
fn replace(exe: &Path, binary: &[u8]) -> std::io::Result<()> {
    let new = exe.with_extension("new");
    let old = exe.with_extension("old");
    std::fs::write(&new, binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    std::fs::rename(&new, exe).inspect_err(|_| {
        // Put the working program back.
        let _ = std::fs::rename(&old, exe);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_newer_releases_that_have_the_files() {
        let release = |tag: &str| {
            serde_json::json!({"tag_name": tag, "assets": [
                {"name": "app", "browser_download_url": "https://x/app"},
                {"name": "SHA256SUMS", "browser_download_url": "https://x/sums"}
            ]})
        };
        let newer = parse_release(&release("v0.10.0"), "0.9.1", "app").unwrap();
        assert_eq!(newer.version, "0.10.0");
        assert!(parse_release(&release("v0.9.1"), "0.9.1", "app").is_none());
        assert!(parse_release(&release("v0.9.0"), "0.9.1", "app").is_none());
        assert!(parse_release(&release("nightly"), "0.9.1", "app").is_none());
        assert!(parse_release(&release("v1.0.0"), "0.9.1", "other").is_none());
    }

    #[test]
    fn rejects_a_download_that_does_not_match() {
        // sha256 of "abc"
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  app\n";
        assert!(verify(b"abc", sums, "app").is_ok());
        assert!(verify(b"abd", sums, "app").is_err());
        assert!(verify(b"abc", sums, "other").is_err());
    }

    #[test]
    fn swaps_the_executable_and_keeps_the_old_one() {
        let dir = std::env::temp_dir().join(format!("oxitune-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        std::fs::write(&exe, b"old").unwrap();
        replace(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(exe.with_extension("old")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }
}
