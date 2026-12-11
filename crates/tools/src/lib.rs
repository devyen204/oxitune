//! The external programs Oxitune relies on: what is missing and how to install
//! it, and a private copy of `yt-dlp` that is kept up to date.
//!
//! Nothing here touches the UI, and every failure leaves the app as it was.

use std::{ffi::OsStr, path::Path, process::Command};

use sha2::{Digest, Sha256};

pub mod ytdlp;

const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

/// A child process that opens no console window of its own on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// First line `program` prints for `flag`, if it runs at all.
fn probe(program: &Path, flag: &str) -> Option<String> {
    let output = command(program).arg(flag).output().ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    })
}

/// A program the user installs; `yt-dlp` is managed by [`ytdlp`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Decodes all audio and video.
    Ffmpeg,
    /// The JavaScript runtime `yt-dlp` needs to read YouTube.
    Deno,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Deno => "deno",
        }
    }

    pub fn guide(self) -> &'static str {
        match self {
            Self::Ffmpeg => "https://ffmpeg.org/download.html",
            Self::Deno => "https://docs.deno.com/runtime/getting_started/installation/",
        }
    }

    /// The command that installs it on this system, where there is a usual one.
    pub fn install_command(self) -> Option<&'static str> {
        let release = if cfg!(target_os = "linux") {
            std::fs::read_to_string("/etc/os-release").unwrap_or_default()
        } else {
            String::new()
        };
        install_command(self, std::env::consts::OS, &release)
    }
}

/// The user's tools that do not run; `dir` is searched before `PATH`.
pub fn missing(dir: Option<&Path>) -> Vec<Tool> {
    let found = |tool: Tool, flag: &str| {
        let name = format!("{}{}", tool.name(), std::env::consts::EXE_SUFFIX);
        dir.is_some_and(|dir| probe(&dir.join(name), flag).is_some())
            || probe(Path::new(tool.name()), flag).is_some()
    };
    [(Tool::Ffmpeg, "-version"), (Tool::Deno, "--version")]
        .into_iter()
        .filter(|(tool, flag)| !found(*tool, flag))
        .map(|(tool, _)| tool)
        .collect()
}

fn install_command(tool: Tool, os: &str, os_release: &str) -> Option<&'static str> {
    // `ID` and `ID_LIKE` name the distribution and what it derives from.
    let family: Vec<&str> = os_release
        .lines()
        .filter_map(|line| {
            line.strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
        })
        .flat_map(|value| value.trim_matches('"').split_whitespace())
        .collect();
    let is = |names: &[&str]| family.iter().any(|id| names.contains(id));
    match (os, tool) {
        ("windows", Tool::Ffmpeg) => Some("winget install Gyan.FFmpeg"),
        ("windows", Tool::Deno) => Some("winget install DenoLand.Deno"),
        ("macos", Tool::Ffmpeg) => Some("brew install ffmpeg"),
        ("macos", Tool::Deno) => Some("brew install deno"),
        ("linux", Tool::Ffmpeg) if is(&["debian", "ubuntu"]) => Some("sudo apt install ffmpeg"),
        // Fedora ships its own build under this name.
        ("linux", Tool::Ffmpeg) if is(&["fedora", "rhel"]) => Some("sudo dnf install ffmpeg-free"),
        ("linux", Tool::Ffmpeg) if is(&["arch"]) => Some("sudo pacman -S ffmpeg"),
        ("linux", Tool::Ffmpeg) if is(&["suse", "opensuse"]) => Some("sudo zypper install ffmpeg"),
        ("linux", Tool::Deno) if is(&["arch"]) => Some("sudo pacman -S deno"),
        // Elsewhere Deno is not packaged; the guide is the honest answer.
        _ => None,
    }
}

/// GET `url`, following redirects.
pub fn download(url: &str) -> Result<Vec<u8>, ureq::Error> {
    ureq::get(url)
        .header("User-Agent", "oxitune-updater")
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()
}

/// Check `data` against `sha256sum` lines: "<hex>  <name>".
///
/// shortcut: the list comes from the same release as the file, so this catches
/// damaged downloads but not a hijacked account; verify a signature before
/// that matters.
pub fn verify(data: &[u8], sums: &str, name: &str) -> Result<(), String> {
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim_start().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_lowercase())
        .ok_or_else(|| format!("the checksum list does not name {name}"))?;
    let actual: String = Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual == expected {
        Ok(())
    } else {
        Err("the download does not match its checksum".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_the_command_of_the_system() {
        let command = |tool, os, release| install_command(tool, os, release);
        assert_eq!(
            command(Tool::Ffmpeg, "windows", ""),
            Some("winget install Gyan.FFmpeg")
        );
        assert_eq!(
            command(
                Tool::Ffmpeg,
                "linux",
                "ID=linuxmint\nID_LIKE=\"ubuntu debian\""
            ),
            Some("sudo apt install ffmpeg")
        );
        assert_eq!(
            command(Tool::Ffmpeg, "linux", "ID=fedora"),
            Some("sudo dnf install ffmpeg-free")
        );
        assert_eq!(
            command(Tool::Deno, "linux", "ID=manjaro\nID_LIKE=arch"),
            Some("sudo pacman -S deno")
        );
        assert_eq!(command(Tool::Deno, "linux", "ID=debian"), None);
        assert_eq!(command(Tool::Ffmpeg, "linux", "ID=nixos"), None);
    }

    #[test]
    fn rejects_a_download_that_does_not_match() {
        // sha256 of "abc"
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  app\n";
        assert!(verify(b"abc", sums, "app").is_ok());
        assert!(verify(b"abd", sums, "app").is_err());
        assert!(verify(b"abc", sums, "other").is_err());
    }
}
