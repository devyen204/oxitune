<p align="center"><img src="brand/banner.png" alt="Oxitune" width="720"></p>

<h3 align="center">Close the browser. Keep the music.</h3>

<p align="center">
A lightweight YouTube Music player for Windows and Linux, written in Rust.<br>
About <b>90 MB of memory</b> while it plays from the tray, against about <b>735 MB</b> for one YouTube Music tab in Chrome.
</p>

<p align="center">
<a href="https://github.com/devyen204/oxitune/releases/latest/download/oxitune-windows-x64.exe"><b>Download for Windows</b></a>
&nbsp;·&nbsp;
<a href="https://github.com/devyen204/oxitune/releases/latest">All releases (Linux too)</a>
&nbsp;·&nbsp;
<a href="https://oxitune.cv">oxitune.cv</a>
</p>

<p align="center">
<a href="https://github.com/devyen204/oxitune/actions/workflows/ci.yml"><img src="https://github.com/devyen204/oxitune/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
<img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license">
</p>

<p align="center"><img src="site/app-home.webp" alt="Oxitune home screen" width="820"></p>

## Why Oxitune

- **No Electron, no browser inside.** Native UI drawn with [`egui`](https://github.com/emilk/egui), audio through [`rodio`](https://github.com/RustAudio/rodio).
- **Plays in the tray.** Close the window and the music keeps going (Windows).
- **Learns your taste.** Listen-again shelves, artist mixes and radios ordered by your habits. The history never leaves your machine.
- **Sing along.** Time-synced lyrics from lrclib.net, the music video when there is one.
- **Skips the filler.** SponsorBlock, a 10-band EQ, playback speed and a sleep timer.
- **No account, no telemetry.** Nothing to sign in to.

*Giao diện có tiếng Việt (mặc định) và tiếng Anh.* The name joins *oxide* (Rust) and *tune*.

<details>
<summary>How the memory numbers were measured</summary>

Five minutes of minimised playback on one Windows 11 machine, all child processes
counted (private memory). Oxitune ranged 60–144 MB, Chrome 724–758 MB. Chrome had a
fresh profile, no extensions, signed out. Not measured over hours; yours will differ.
</details>

| Lyrics | Search | Equalizer |
| --- | --- | --- |
| <img src="site/app-lyrics.webp" alt="Synced lyrics" width="260"> | <img src="site/app-search.webp" alt="Search" width="260"> | <img src="site/app-eq.webp" alt="10-band equalizer" width="260"> |

## All features

- Personal home shelves from your own listening history (listen again, your
  usual at this hour, artist mixes, discovery) and radios reordered to your
  taste; the history stays on this machine and can be switched off or cleared
- Home page built from the YouTube Music `FEmusic_home` shelves, with genre
  chips and refresh
- Search YouTube Music (songs, then videos) through Innertube; play a single result
  (which starts a radio) or play all results in order
- Streaming playback: yt-dlp resolves the direct audio URL and ffmpeg decodes
  it into the player, so the first note starts without a full download; the
  next track's URL is prefetched while the current one plays
- Optional music video in the Player view (theatre) when the track has one
- Radio playback: opening any track starts a fresh YouTube Music radio around
  it; when it ends the next suggestion plays automatically, with no queue to
  manage; long radios keep loading more suggestions
- Previous/next, repeat off/all/one, shuffle, restored on startup; repeat-one
  restarts without resolving the URL
- Playlists: save the current playback, load/delete, add the current track
- Import any public YouTube playlist or mix URL into playback
- Download the current track as mp3 into the music folder (configurable), named
  after its title, with embedded metadata and cover art
- 10-band equalizer with presets (Flat/Bass/Vocal/Rock/Pop/Classical),
  playback speed 0.5x–2.0x
- Synced lyrics from lrclib.net (LRC), highlighted and auto-scrolled, with a
  search fallback and duration/artist matching
- SponsorBlock auto-skip (including music-offtopic segments, overlapping
  segments merged)
- Sleep timer (15/30/60/90 min)
- Back/forward navigation between views
- Interface in Vietnamese (default) or English, switchable in Settings
- Media controls: MPRIS on Linux (via souvlaki), including volume and position
- Only one instance runs; launching again brings the window forward
- Windows: closing the window keeps the music playing from a tray icon (open,
  play/pause, next, previous, quit), with video and covers released meanwhile
- Settings and playback state persisted in the platform config dir
  (`oxitune/settings.json`, `oxitune/playlists.json`)

### Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Space` | Play / pause (restarts when stopped at the end) |
| `Ctrl+→` / `Ctrl+←` | Next / previous track |
| `→` / `←` | Seek ±5 s |
| `Ctrl+↑` / `Ctrl+↓` | Volume ±5 % |
| `M` | Mute |
| `S` | Shuffle upcoming tracks |
| `R` | Cycle repeat mode |
| `V` | Player (video/theatre) view |
| `Esc` | Back |
| `Ctrl+F` | Focus search |

## Build from source

### Requirements

- Rust 1.88+
- `ffmpeg` (decodes audio and video); Oxitune says when it is missing and how
  to install it
- `yt-dlp` is downloaded and kept up to date by Oxitune itself (can be switched
  off, then the one on `PATH` is used)
- An audio output device

On Debian/Ubuntu the build also needs `libasound2-dev` and the usual
X11/Wayland development headers (`libxkbcommon-dev`, `libx11-dev`,
`libxcb1-dev`, `libxcb-render0-dev`, `libxcb-shape0-dev`,
`libxcb-xfixes0-dev`, `libwayland-dev`, `libgl1-mesa-dev`).

### Run

```bash
cargo run -p oxitune-app --release
```

### Install (Linux)

```bash
cargo build --release -p oxitune-app
install -Dm755 target/release/oxitune ~/.local/bin/oxitune
install -Dm644 packaging/oxitune.desktop ~/.local/share/applications/oxitune.desktop
install -Dm644 packaging/oxitune.svg ~/.local/share/icons/hicolor/scalable/apps/oxitune.svg
```

## Privacy

- No account and no telemetry. Settings, playlists and listening history are
  plain JSON files in your config directory; history can be switched off or
  cleared in Settings.
- Network requests go to YouTube (home, search, radios, streams, covers),
  lrclib.net (lyrics), SponsorBlock, and GitHub to check for a new release (can be
  switched off).
- A loopback port (127.0.0.1:47632) keeps a single instance running.

## Layout

```
crates/core/      domain types: queue, library, lyrics, history (no I/O)
crates/ytmusic/   YouTube Music (Innertube, yt-dlp), lyrics, SponsorBlock
crates/tools/     external programs: detection, yt-dlp updates
crates/player/    ffmpeg decoding, 10-band EQ, speed, video frames
crates/app/       egui UI, tray, background worker (binary `oxitune`)
```

## Roadmap

Not done yet:

1. **YouTube Music** – sign-in, library and likes via Innertube (home and
   search and autoplay already use Innertube)
2. **Desktop integration** – tray icon on Linux/macOS, global media keys on Windows/macOS,
   track-change notifications, Discord Rich Presence
3. **Playback** – gapless playback and crossfade
4. **Extras** – Last.fm/ListenBrainz scrobbling, local file playback, plugin
   system (native trait-based)
5. **Packaging** – AppImage/deb/rpm, dmg, MSI, auto-update

## Contributing

Bug reports and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md),
the [code of conduct](CODE_OF_CONDUCT.md) and the [security policy](SECURITY.md).

## Disclaimer

This is an unofficial, non-commercial project, not affiliated with, authorised or
endorsed by Google LLC or YouTube. "YouTube" and "YouTube Music" are trademarks
of their owner. It relies on unofficial interfaces that can change or break at
any time. You are responsible for following YouTube's Terms of Service and the
copyright law that applies to you, including when using the download feature.

## License

[MIT](LICENSE). Inspired by
[pear-desktop](https://github.com/pear-devs/pear-desktop). The bundled Noto fonts are under the
[SIL Open Font License](crates/app/assets/LICENSE).
