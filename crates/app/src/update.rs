//! Self-update from GitHub releases: find a newer one, download its bare
//! executable, check it against `SHA256SUMS` and swap it in.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use oxitune_tools::{download, verify};
use serde_json::Value;

const LATEST: &str = "https://api.github.com/repos/devyen204/oxitune/releases/latest";
/// Started by an update: the outgoing instance may still hold its port.
pub const RESTARTED: &str = "--restarted";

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

#[derive(Debug, Default)]
pub struct Check {
    pub release: Option<Release>,
    /// Missing on legacy releases. Only an explicit policy can lift a cached block.
    pub minimum: Option<String>,
}

pub fn check() -> Result<Check, String> {
    let Some(asset) = ASSET else {
        return Ok(Check::default());
    };
    match ureq::get(LATEST)
        .header("User-Agent", "oxitune-updater")
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build()
        .call()
    {
        Ok(mut response) => {
            let body = response
                .body_mut()
                .with_config()
                .limit(2_000_000)
                .read_to_vec()
                .map_err(|err| err.to_string())?;
            let value: Value = serde_json::from_slice(&body).map_err(|err| err.to_string())?;
            parse_check(&value, env!("CARGO_PKG_VERSION"), asset)
        }
        // Nothing has been released yet.
        Err(ureq::Error::StatusCode(404)) => Ok(Check::default()),
        Err(err) => Err(err.to_string()),
    }
}

fn parse_check(value: &Value, current: &str, asset: &str) -> Result<Check, String> {
    let release = parse_release(value, current, asset);
    let body = value["body"].as_str().unwrap_or_default();
    let mut markers = body
        .lines()
        .filter_map(|line| line.trim().strip_prefix("<!-- oxitune-min-version:"));
    let Some(marker) = markers.next() else {
        return Ok(Check {
            release,
            minimum: None,
        });
    };
    let minimum = marker
        .strip_suffix("-->")
        .ok_or("Invalid minimum version marker")?
        .trim();
    let floor = version(minimum).ok_or("Invalid minimum version")?;
    let latest = value["tag_name"]
        .as_str()
        .and_then(version)
        .ok_or("Invalid release tag")?;
    if markers.next().is_some() || floor > latest {
        return Err("Inconsistent minimum version policy".into());
    }
    if requires_update(current, minimum) && release.is_none() {
        return Err("Required update has no installable build or checksum".into());
    }
    Ok(Check {
        release,
        minimum: Some(minimum.to_owned()),
    })
}

pub fn requires_update(current: &str, minimum: &str) -> bool {
    matches!((version(current), version(minimum)), (Some(running), Some(floor)) if running < floor)
}

/// Cache only the version floor. Never trust a local file for executable URLs.
pub fn cached_requirement(path: &Path, current: &str) -> Option<String> {
    let minimum = std::fs::read_to_string(path).ok()?;
    requires_update(current, minimum.trim()).then(|| minimum.trim().to_owned())
}

pub fn save_policy(path: &Path, minimum: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, minimum)
}

/// Download, verify and replace the running executable; returns its path.
pub fn install(release: &Release) -> Result<PathBuf, String> {
    let asset = ASSET.ok_or("no build is published for this system")?;
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let sums = download(&release.sums_url).map_err(|err| err.to_string())?;
    let binary = download(&release.binary_url).map_err(|err| err.to_string())?;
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

/// "v1.2.3" or "1.2.3".
fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut next = || {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        part.parse().ok()
    };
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
    fn minimum_is_inclusive_and_independent_of_optional_updates() {
        assert!(requires_update("0.9.99", "v0.10.0"));
        assert!(!requires_update("0.10.0", "0.10.0"));
        assert!(!requires_update("0.10.1", "0.10.0"));
        let mut data = serde_json::json!({
            "tag_name": "v0.11.0",
            "body": "Release notes\r\n<!-- oxitune-min-version: 0.10.0 -->\r\n",
            "assets": [
                {"name":"app", "browser_download_url":"https://example.invalid/app"},
                {"name":"SHA256SUMS", "browser_download_url":"https://example.invalid/sums"}
            ]
        });
        let check = parse_check(&data, "0.9.99", "app").unwrap();
        assert_eq!(check.minimum.as_deref(), Some("0.10.0"));
        assert_eq!(check.release.unwrap().version, "0.11.0");
        assert!(parse_check(&data, "0.9.99", "unsupported").is_err());
        data["assets"].as_array_mut().unwrap().pop();
        assert!(parse_check(&data, "0.9.99", "app").is_err());
        assert!(parse_check(&data, "0.10.0", "app").is_ok());
    }

    #[test]
    fn invalid_or_ambiguous_policy_cannot_force_an_update() {
        let mut data = serde_json::json!({"tag_name":"v1.2.0", "body":"old release"});
        assert!(
            parse_check(&data, "1.2.0", "app")
                .unwrap()
                .minimum
                .is_none()
        );
        for value in [
            "1.2.1",
            "1.2",
            "1.2.0-beta",
            "01.2.0",
            "+1.2.0",
            "1.0.0 -->\n<!-- oxitune-min-version: 1.1.0",
        ] {
            data["body"] = Value::String(format!("<!-- oxitune-min-version: {value} -->"));
            assert!(parse_check(&data, "1.2.0", "app").is_err(), "{value}");
        }
    }

    #[test]
    fn known_minimum_survives_offline_restart_and_can_be_lowered() {
        let path = std::env::temp_dir().join(format!("oxitune-minimum-{}", std::process::id()));
        save_policy(&path, "1.2.0").unwrap();
        assert_eq!(cached_requirement(&path, "1.1.9").as_deref(), Some("1.2.0"));
        assert_eq!(cached_requirement(&path, "1.2.0"), None);
        save_policy(&path, "1.1.9").unwrap();
        assert_eq!(cached_requirement(&path, "1.1.9"), None);
        std::fs::remove_file(path).unwrap();
    }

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
