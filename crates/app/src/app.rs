use std::{
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use eframe::egui;
use oxitune_core::{
    EQ_BANDS, Lang, Library, Lyrics, Playlist, Queue, RepeatMode, Settings, SkipSegments, Track,
    WindowPlacement, format_duration, parse_lrc,
};
use oxitune_player::{
    Player, PlayerError, VIDEO_HEIGHT, VIDEO_WIDTH, VideoStream, eq::EQ_FREQUENCIES,
};
use oxitune_tools::Tool;
use oxitune_ytmusic::{HomeItem, HomeShelf, StreamUrls};

use crate::{
    desktop::{self, Signal},
    i18n::tr,
    mpris::{Mpris, MprisCommand, Playback},
    personal::Habits,
    theme,
    update::{self, Release},
    worker::{Command, Event, Worker, default_download_dir},
};

fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("oxitune")
}

const SIDEBAR_WIDTH: f32 = 240.0;

/// Retain the allocation between uploads. If egui still owns the previous
/// image, give it time to finish instead of mutating or copying that image.
fn video_converter() -> impl FnMut(&[u8]) -> Arc<egui::ColorImage> {
    let size = [VIDEO_WIDTH as usize, VIDEO_HEIGHT as usize];
    let mut image = Arc::new(egui::ColorImage::default());
    move |rgb| {
        if let Some(reusable) = Arc::get_mut(&mut image)
            && reusable.size == size
        {
            for (pixel, &[r, g, b]) in reusable.pixels.iter_mut().zip(rgb.as_chunks::<3>().0) {
                *pixel = egui::Color32::from_rgb(r, g, b);
            }
        } else {
            image = Arc::new(egui::ColorImage::from_rgb(size, rgb));
        }
        Arc::clone(&image)
    }
}

/// Ready-made equalizer curves, applied to [`EQ_BANDS`] bands (31 Hz..16 kHz).
const EQ_PRESETS: &[(&str, [f32; EQ_BANDS])] = &[
    ("Flat", [0.0; EQ_BANDS]),
    (
        "Bass",
        [7.0, 6.0, 5.0, 3.0, 1.0, 0.0, -1.0, -2.0, -3.0, -4.0],
    ),
    (
        "Vocal",
        [-3.0, -2.0, -1.0, 0.0, 2.0, 4.0, 5.0, 4.0, 2.0, 0.0],
    ),
    ("Rock", [5.0, 4.0, 2.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 2.0]),
    ("Pop", [2.0, 1.0, 0.0, 1.0, 3.0, 3.0, 2.0, 1.0, 1.0, 1.0]),
    (
        "Classical",
        [4.0, 3.0, 2.0, 1.0, 0.0, 0.0, -1.0, -2.0, -2.0, -3.0],
    ),
];

/// Where programs shipped beside the app would be.
fn app_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
}

fn tools_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("oxitune")
        .join("tools")
        .join("yt-dlp")
}

/// The saved settings, or the defaults.
pub fn load_settings() -> Settings {
    std::fs::read_to_string(config_dir().join("settings.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Settings>(&raw).ok())
        .unwrap_or_default()
        .sanitized()
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("oxitune")
        .join("audio")
}

/// The track `advance_next` will play: the next one in the queue, else the
/// first new radio suggestion.
fn upcoming<'a>(queue: &'a Queue, related: &'a [Track], radio: bool) -> Option<&'a Track> {
    let lone_seed = radio && queue.tracks().len() == 1;
    queue.peek_next().filter(|_| !lone_seed).or_else(|| {
        related
            .iter()
            .find(|track| radio && queue.tracks().iter().all(|queued| queued.id != track.id))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Search,
    /// Theatre: large video/artwork with the controls bar.
    NowPlaying,
}

pub struct App {
    repaint: egui::Context,
    worker: Worker,
    mpris: Mpris,
    player: Option<Player>,
    player_error: Option<String>,
    queue: Queue,
    library: Library,
    settings: Settings,
    search_query: String,
    search_results: Vec<Track>,
    searching: bool,
    view: View,
    /// Player page right column: lyrics instead of the up-next list.
    show_lyrics_tab: bool,
    home: Vec<HomeShelf>,
    habits: Habits,
    /// Requests from the tray and from later launches.
    signals: Receiver<Signal>,
    #[cfg(windows)]
    signal_sender: mpsc::Sender<Signal>,
    #[cfg(windows)]
    tray: Option<desktop::Tray>,
    /// In the tray: music plays, nothing is drawn.
    background: bool,
    /// The window lost focus since it went to the tray.
    left_foreground: bool,
    quitting: bool,
    /// A newer release, offered in the top bar.
    update: Option<Release>,
    required_version: Option<String>,
    checking_update: bool,
    update_error: Option<String>,
    updating: bool,
    /// Programs the user still has to install.
    missing_tools: Vec<Tool>,
    yt_dlp_version: Option<String>,
    checking_tools: bool,
    tools_checked_at: Instant,
    update_checked_at: Instant,
    /// Shelves built from the listening history, shown above YouTube's.
    personal: Vec<HomeShelf>,
    home_loading: bool,
    home_error: Option<String>,
    related_loading: bool,
    wait_for_related: bool,
    play_after_import: bool,
    status: String,
    now_playing: Option<Track>,
    pending: Option<Track>,
    /// Seek requested while the next track was still loading; applied once
    /// that track starts, so the old track is never seeked by mistake.
    pending_seek: Option<Duration>,
    /// Stream URLs resolved ahead of time for the next track.
    prefetched: Option<(String, StreamUrls, Instant)>,
    /// Id being resolved ahead of time, so it is not asked for twice.
    prefetching: Option<String>,
    /// Views visited, for the back/forward buttons.
    view_history: Vec<View>,
    view_forward: Vec<View>,
    finished_handled: bool,
    /// Set after one recovery attempt for a dropped stream, so a broken
    /// connection can never loop forever.
    stream_retried: bool,
    /// Tracks in a row that ended the moment they started.
    failed_in_a_row: u8,
    seek_seconds: f32,
    downloading: Option<String>,
    download_dir_text: String,
    lyrics: Option<Lyrics>,
    plain_lyrics: Option<String>,
    lyrics_loading: bool,
    skip_segments: SkipSegments,
    /// Radio mix around the current track, used when the queue ends.
    related: Vec<Track>,
    playlist_name: String,
    import_url: String,
    importing: bool,
    show_settings: bool,
    sleep_deadline: Option<Instant>,
    muted: bool,
    volume_before_mute: f32,
    /// Settings changed since the last write; flushed at most twice a second
    /// so dragging a slider does not rewrite the file every frame.
    settings_dirty: bool,
    settings_saved_at: Instant,
    focus_search: bool,
    window_title: String,
    config_path: PathBuf,
    library_path: PathBuf,
    /// Running video decoder for the current track, when it has a video.
    video: Option<VideoStream<Arc<egui::ColorImage>>>,
    video_url: Option<String>,
    video_texture: Option<egui::TextureHandle>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, instance: Option<TcpListener>) -> Self {
        let (signal_sender, signals) = mpsc::channel();
        if let Some(listener) = instance {
            let (sender, ctx) = (signal_sender.clone(), cc.egui_ctx.clone());
            desktop::serve(listener, move || {
                let _ = sender.send(Signal::Show);
                ctx.request_repaint();
            });
        }
        #[cfg(windows)]
        let tray_context = cc.egui_ctx.clone();
        let config_path = config_dir().join("settings.json");
        let library_path = config_dir().join("playlists.json");

        let settings = load_settings();

        let library: Library = std::fs::read_to_string(&library_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();

        let (mut player, player_error) = match Player::new() {
            Ok(mut player) => {
                player.set_volume(settings.volume);
                (Some(player), None)
            }
            Err(err) => (None, Some(err.to_string())),
        };
        if let Some(player) = &mut player {
            let _ = player.set_eq(settings.eq_enabled, settings.eq_gains);
            let _ = player.set_speed(settings.playback_speed);
        }

        let mut queue = Queue::new();
        queue.set_repeat(settings.repeat);
        queue.restore(settings.queue.clone(), settings.queue_index);
        // Restore the last song without auto-playing: it is shown in the
        // transport and Play starts it.
        if queue.current().is_none()
            && let Some(track) = settings.last_track.clone()
        {
            let index = queue.enqueue(track);
            let _ = queue.play_at(index);
        }
        let initial_track = queue.current().cloned();

        let download_dir_text = settings
            .download_dir
            .as_ref()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let initial_volume = settings.volume;
        let language = settings.language;

        theme::install(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);

        let worker = Worker::spawn(app_dir(), tools_dir(), cache_dir());
        worker.send(Command::FetchHome);

        let mut app = Self {
            repaint: cc.egui_ctx.clone(),
            worker,
            mpris: Mpris::new(),
            player,
            player_error,
            queue,
            library,
            settings,
            search_query: String::new(),
            search_results: Vec::new(),
            searching: false,
            view: View::Home,
            show_lyrics_tab: false,
            home: Vec::new(),
            habits: Habits::load(config_dir().join("history.json")),
            personal: Vec::new(),
            signals,
            #[cfg(windows)]
            signal_sender,
            #[cfg(windows)]
            tray: None,
            background: false,
            left_foreground: false,
            quitting: false,
            update: None,
            required_version: update::cached_requirement(
                &config_dir().join("min-version"),
                env!("CARGO_PKG_VERSION"),
            ),
            checking_update: false,
            update_error: None,
            updating: false,
            missing_tools: Vec::new(),
            yt_dlp_version: None,
            checking_tools: false,
            tools_checked_at: Instant::now(),
            update_checked_at: Instant::now(),
            home_loading: true,
            home_error: None,
            related_loading: false,
            wait_for_related: false,
            play_after_import: false,
            status: tr(language, "Ready", "Sẵn sàng").to_owned(),
            now_playing: initial_track,
            pending: None,
            pending_seek: None,
            prefetched: None,
            prefetching: None,
            view_history: Vec::new(),
            view_forward: Vec::new(),
            finished_handled: true,
            stream_retried: false,
            failed_in_a_row: 0,
            seek_seconds: 0.0,
            downloading: None,
            download_dir_text,
            lyrics: None,
            plain_lyrics: None,
            lyrics_loading: false,
            skip_segments: SkipSegments::default(),
            related: Vec::new(),
            playlist_name: String::new(),
            import_url: String::new(),
            importing: false,
            show_settings: false,
            sleep_deadline: None,
            muted: false,
            volume_before_mute: initial_volume,
            settings_dirty: false,
            settings_saved_at: Instant::now(),
            focus_search: false,
            window_title: "Oxitune".to_owned(),
            config_path,
            library_path,
            video: None,
            video_url: None,
            video_texture: None,
        };
        app.refresh_personal(true);
        app.check_updates(false);
        app.check_tools();
        #[cfg(windows)]
        app.create_tray(&tray_context);
        app
    }

    #[cfg(windows)]
    fn create_tray(&mut self, ctx: &egui::Context) {
        let (sender, ctx) = (self.signal_sender.clone(), ctx.clone());
        // Dropped first: two icons must not exist at once.
        self.tray = None;
        self.tray = desktop::Tray::new(self.settings.language, move |signal| {
            let _ = sender.send(signal);
            ctx.request_repaint();
        });
    }

    /// Only with a tray icon is there a way back, so only then keep running.
    fn can_run_in_background(&self) -> bool {
        #[cfg(windows)]
        return self.tray.is_some();
        #[cfg(not(windows))]
        false
    }

    fn handle_desktop(&mut self, ctx: &egui::Context) {
        while let Ok(signal) = self.signals.try_recv() {
            match signal {
                Signal::Show => self.show_window(ctx),
                Signal::Toggle => self.toggle_pause(),
                Signal::Next => self.advance_next(),
                Signal::Previous => self.advance_prev(),
                Signal::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        let (close, focused) = ctx.input(|input| {
            let viewport = input.viewport();
            (viewport.close_requested(), viewport.focused == Some(true))
        });
        if close && !self.quitting && self.can_run_in_background() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.enter_background(ctx);
        } else if self.background {
            // Brought back some other way, such as Alt+Tab.
            if !focused {
                self.left_foreground = true;
            } else if self.left_foreground {
                self.show_window(ctx);
            }
        }
    }

    fn enter_background(&mut self, ctx: &egui::Context) {
        self.background = true;
        self.left_foreground = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        #[cfg(windows)]
        desktop::set_taskbar_button(&self.window_title, false);
        // Nothing is on screen: free the video decoder and every cover.
        self.stop_video();
        ctx.forget_all_images();
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        if !std::mem::take(&mut self.background) {
            return;
        }
        #[cfg(windows)]
        desktop::set_taskbar_button(&self.window_title, true);
        if self
            .player
            .as_ref()
            .is_some_and(|player| !player.is_paused())
        {
            let position = self.player.as_ref().and_then(Player::position);
            self.start_video(position.unwrap_or_default());
        }
    }

    fn check_updates(&mut self, manual: bool) {
        if !self.updating && !self.checking_update {
            self.checking_update = true;
            self.update_error = None;
            self.update_checked_at = Instant::now();
            self.worker.send(Command::CheckUpdate { manual });
        }
    }

    fn required_update_ui(&mut self, ctx: &egui::Context) {
        let lang = self.settings.language;
        let minimum = self.required_version.clone().unwrap_or_default();
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.heading(tr(lang, "Update required", "Cần cập nhật Oxitune"));
                ui.add_space(12.0);
                ui.label(format!(
                    "Oxitune {} · {} {minimum}",
                    env!("CARGO_PKG_VERSION"),
                    tr(lang, "Minimum version", "Phiên bản tối thiểu")
                ));
                ui.label(tr(
                    lang,
                    "Update to continue listening.",
                    "Cập nhật để tiếp tục nghe nhạc.",
                ));
                ui.add_space(16.0);
                if self.updating || self.checking_update {
                    ui.spinner();
                    ui.label(if self.updating {
                        tr(lang, "Installing update…", "Đang cài bản cập nhật…")
                    } else {
                        tr(lang, "Checking for updates…", "Đang kiểm tra bản mới…")
                    });
                } else {
                    if let Some(release) = &self.update {
                        let label = format!(
                            "{} {}",
                            tr(lang, "Update to", "Cập nhật lên"),
                            release.version
                        );
                        if ui.button(label).clicked() {
                            self.install_update();
                        }
                    }
                    if ui.button(tr(lang, "Check again", "Kiểm tra lại")).clicked() {
                        self.check_updates(true);
                    }
                    ui.hyperlink_to(
                        tr(lang, "Download manually", "Tải bản cài đặt thủ công"),
                        "https://github.com/devyen204/oxitune/releases/latest",
                    );
                }
                if let Some(error) = &self.update_error {
                    ui.colored_label(theme::DANGER, error);
                }
                ui.add_space(16.0);
                if !self.updating && ui.button(tr(lang, "Quit", "Thoát")).clicked() {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
        if self.updating && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        while let Ok(signal) = self.signals.try_recv() {
            match signal {
                Signal::Show => self.show_window(ctx),
                Signal::Quit if !self.updating => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                }
                _ => {}
            }
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    /// Note where the window is, while it is on screen as a normal window.
    fn remember_window(&mut self, ctx: &egui::Context) {
        let (outer, inner, maximized, minimized) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.outer_rect,
                viewport.inner_rect,
                viewport.maximized == Some(true),
                viewport.minimized == Some(true),
            )
        });
        let (Some(outer), Some(inner), false) = (outer, inner, minimized) else {
            return;
        };
        let mut seen = WindowPlacement {
            x: outer.min.x,
            y: outer.min.y,
            width: inner.width(),
            height: inner.height(),
            maximized,
        };
        // Maximised, keep the size to go back to.
        if let (true, Some(before)) = (maximized, self.settings.window) {
            seen = WindowPlacement {
                maximized,
                ..before
            };
        }
        if seen.is_usable() && self.settings.window != Some(seen) {
            self.settings.window = Some(seen);
            self.settings_dirty = true;
        }
    }

    fn check_tools(&mut self) {
        if !std::mem::replace(&mut self.checking_tools, true) {
            self.tools_checked_at = Instant::now();
            self.worker.send(Command::CheckTools {
                update: self.settings.update_yt_dlp,
            });
        }
    }

    /// What is missing and how to get it, until it is installed.
    fn missing_tools_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        for tool in self.missing_tools.clone() {
            ui.horizontal_wrapped(|ui| {
                let why = match tool {
                    Tool::Ffmpeg => tr(lang, "needed to play anything", "cần để phát nhạc"),
                };
                let missing = tr(lang, "Missing", "Thiếu");
                ui.label(
                    egui::RichText::new(format!("⚠ {missing} {} — {why}.", tool.name()))
                        .color(theme::ACCENT),
                );
                if let Some(command) = tool.install_command() {
                    ui.code(command);
                    if ui.button(tr(lang, "Copy", "Sao chép")).clicked() {
                        ui.ctx().copy_text(command.to_owned());
                    }
                }
                ui.hyperlink_to(tr(lang, "Guide", "Hướng dẫn"), tool.guide());
            });
        }
        ui.horizontal_wrapped(|ui| {
            if self.checking_tools {
                ui.spinner();
            } else if ui.button(tr(lang, "Check again", "Kiểm tra lại")).clicked() {
                self.check_tools();
            }
            ui.label(theme::small(tr(
                lang,
                "Run the command in a terminal, then come back here.",
                "Chạy lệnh trong terminal rồi quay lại đây.",
            )));
        });
    }

    fn install_update(&mut self) {
        if !self.updating
            && !self.checking_update
            && let Some(release) = self.update.clone()
        {
            self.update_error = None;
            self.updating = true;
            self.status = format!(
                "{} {}…",
                tr(self.settings.language, "Updating to", "Đang cập nhật lên"),
                release.version
            );
            self.worker.send(Command::InstallUpdate(release));
        }
    }

    /// Rebuild the personal shelves; `discover` also asks for new radio picks.
    fn refresh_personal(&mut self, discover: bool) {
        if !self.settings.history_enabled {
            self.personal.clear();
            return;
        }
        if discover && !self.habits.is_empty() {
            let seeds = self.habits.taste().favourites(3);
            self.worker.send(Command::Discover(seeds));
        }
        self.personal = self.habits.shelves(self.settings.language);
    }

    /// Close the current listen and show what it changed.
    fn finish_listen(&mut self) {
        if self.habits.finish() {
            self.refresh_personal(false);
        }
    }

    fn save_settings(&mut self) {
        self.settings_dirty = true;
        self.flush_settings(false);
    }

    /// Write the settings file, at most twice a second unless `force`.
    fn flush_settings(&mut self, force: bool) {
        if !self.settings_dirty {
            return;
        }
        if !force && self.settings_saved_at.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.queue.tracks().clone_into(&mut self.settings.queue);
        self.settings.queue_index = self.queue.current_index();
        self.settings_saved_at = Instant::now();
        if let Some(parent) = self.config_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.settings)
            && std::fs::write(&self.config_path, json).is_ok()
        {
            self.settings_dirty = false;
        }
    }

    fn save_library(&self) {
        if let Some(parent) = self.library_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.library) {
            let _ = std::fs::write(&self.library_path, json);
        }
    }

    /// Show a view without touching the history.
    fn show_view(&mut self, view: View) {
        let was_theatre = self.view == View::NowPlaying;
        self.view = view;
        if view == View::NowPlaying {
            if !was_theatre {
                let position = self
                    .player
                    .as_ref()
                    .and_then(Player::position)
                    .unwrap_or_default();
                self.start_video(position);
            }
        } else if was_theatre {
            self.stop_video();
        }
    }

    fn switch_view(&mut self, view: View) {
        if view == self.view {
            return;
        }
        self.view_history.push(self.view);
        self.view_forward.clear();
        self.show_view(view);
    }

    fn go_back(&mut self) {
        if let Some(previous) = self.view_history.pop() {
            self.view_forward.push(self.view);
            self.show_view(previous);
        }
    }

    fn go_forward(&mut self) {
        if let Some(next) = self.view_forward.pop() {
            self.view_history.push(self.view);
            self.show_view(next);
        }
    }

    // --- actions -----------------------------------------------------------

    fn start_search(&mut self) {
        let query = self.search_query.trim().to_owned();
        if query.is_empty() || self.searching {
            return;
        }
        self.switch_view(View::Search);
        self.searching = true;
        self.status = format!(
            "{} \"{query}\"…",
            tr(self.settings.language, "Searching", "Đang tìm")
        );
        self.worker.send(Command::Search { query, limit: 25 });
    }

    /// Single-track playback: drop whatever was queued and start a fresh radio
    /// around this track. YouTube suggestions continue when it ends.
    fn play_track(&mut self, track: Track) {
        self.queue.clear();
        self.related.clear();
        self.wait_for_related = false;
        let index = self.queue.enqueue(track);
        self.play_index(index);
    }

    fn play_index(&mut self, index: usize) {
        if self.queue.play_at(index).is_ok() {
            self.request_current();
        }
    }

    /// Resolve the next track's stream URL while the current one plays.
    fn upcoming(&self) -> Option<Track> {
        upcoming(&self.queue, &self.related, self.settings.autoplay).cloned()
    }

    fn prefetch_next(&mut self) {
        let Some(next) = self.upcoming() else {
            return;
        };
        if next.id.starts_with("local:") {
            return;
        }
        if self
            .now_playing
            .as_ref()
            .is_some_and(|track| track.id == next.id)
        {
            return;
        }
        if self
            .prefetched
            .as_ref()
            .is_some_and(|(id, _, _)| *id == next.id)
        {
            return;
        }
        if self.prefetching.as_ref() == Some(&next.id) {
            return;
        }
        self.prefetching = Some(next.id.clone());
        self.worker.send(Command::Prefetch {
            track: next,
            video: true,
        });
    }

    fn request_current(&mut self) {
        let Some(track) = self.queue.current().cloned() else {
            return;
        };
        self.stop_video();
        self.video_url = None;
        self.pending_seek = None;
        self.seek_seconds = 0.0;
        // Local files (dropped onto the window) bypass yt-dlp entirely.
        if let Some(path) = track.id.strip_prefix("local:") {
            let path = PathBuf::from(path);
            self.pending = None;
            self.start_playback(track, &path);
            return;
        }
        self.status = format!(
            "{} {}…",
            tr(self.settings.language, "Loading", "Đang tải"),
            track.title
        );
        self.pending = Some(track.clone());
        self.now_playing = Some(track.clone());
        self.finished_handled = true;

        // URLs resolved ahead of time while the previous track was playing.
        if let Some((id, urls, at)) = self.prefetched.take()
            && id == track.id
            && at.elapsed() < Duration::from_secs(30 * 60)
        {
            self.pending = None;
            self.start_streaming(track, urls);
            return;
        }

        self.worker.send(Command::Prepare { track, video: true });
    }

    fn advance_next(&mut self) {
        // "Repeat all" over a lone radio seed would loop it forever.
        let lone_seed = self.settings.autoplay
            && self.queue.repeat() == RepeatMode::All
            && self.queue.tracks().len() == 1;
        if lone_seed || self.queue.next_track().is_none() {
            if !self.settings.autoplay {
                self.status = tr(self.settings.language, "End of queue", "Hết hàng đợi").to_owned();
                self.save_settings();
                return;
            }
            if self.related.is_empty() {
                // The radio mix may still be loading; continue when it arrives.
                self.wait_for_related = true;
                self.status = tr(
                    self.settings.language,
                    "Loading YouTube suggestions…",
                    "Đang tải gợi ý từ YouTube…",
                )
                .to_owned();
                if !self.related_loading
                    && let Some(track) = self.queue.current().cloned()
                {
                    self.related_loading = true;
                    self.worker.send(Command::FetchRelated(track));
                }
                return;
            }
            self.wait_for_related = false;
            let existing: std::collections::HashSet<String> = self
                .queue
                .tracks()
                .iter()
                .map(|track| track.id.clone())
                .collect();
            let more: Vec<Track> = std::mem::take(&mut self.related)
                .into_iter()
                .filter(|track| !existing.contains(&track.id))
                .collect();
            if more.is_empty() {
                self.status = tr(self.settings.language, "End of queue", "Hết hàng đợi").to_owned();
                self.save_settings();
                return;
            }
            // Not shuffled: the radio is already ordered by taste.
            self.queue.enqueue_many(more);
            self.queue.next_track();
        }
        if self.queue.current_index().is_some() {
            self.request_current();
        } else {
            self.status = tr(self.settings.language, "End of queue", "Hết hàng đợi").to_owned();
        }
        self.save_settings();
    }

    fn advance_prev(&mut self) {
        // Same habit as the YouTube Music bar: restart the current song when
        // it has been playing for a while, otherwise go to the previous one.
        let position = self
            .player
            .as_ref()
            .and_then(Player::position)
            .unwrap_or_default();
        if self.pending.is_none() && position > Duration::from_secs(3) {
            self.seek(Duration::ZERO);
            return;
        }
        if self.queue.prev_track().is_some() {
            self.request_current();
        } else {
            self.status = tr(self.settings.language, "Start of queue", "Đầu hàng đợi").to_owned();
        }
        self.save_settings();
    }

    fn stop(&mut self) {
        self.finish_listen();
        if let Some(player) = &mut self.player {
            player.stop();
        }
        self.stop_video();
        self.video_url = None;
        self.now_playing = None;
        self.pending = None;
        self.pending_seek = None;
        self.finished_handled = true;
        self.seek_seconds = 0.0;
        self.lyrics = None;
        self.plain_lyrics = None;
        self.skip_segments = SkipSegments::default();
        self.status = tr(self.settings.language, "Stopped", "Đã dừng").to_owned();
    }

    fn toggle_pause(&mut self) {
        if self.player.is_none() {
            self.status = tr(
                self.settings.language,
                "No audio output available",
                "Không có thiết bị âm thanh",
            )
            .to_owned();
            return;
        }
        // Nothing loaded (first launch, after Stop, or the song reached its
        // end): Play starts the current queue item instead of poking an empty
        // sink.
        let ready = self
            .player
            .as_ref()
            .is_some_and(|player| player.has_track() && !player.is_finished());
        if !ready {
            if self.pending.is_none() && !self.wait_for_related && self.queue.current().is_some() {
                self.request_current();
            }
            return;
        }
        if let Some(player) = &mut self.player {
            player.toggle_pause();
        }
        let paused = self
            .player
            .as_ref()
            .is_some_and(|player| player.is_paused());
        if paused {
            self.stop_video();
        } else {
            let position = self
                .player
                .as_ref()
                .and_then(|player| player.position())
                .unwrap_or_default();
            self.start_video(position);
        }
    }

    fn seek(&mut self, position: Duration) {
        // A track is still being resolved: remember the target and apply it
        // when playback starts, instead of seeking the outgoing song.
        if self.pending.is_some() || !self.player.as_ref().is_some_and(Player::has_track) {
            self.pending_seek = Some(position);
            self.status = format!(
                "{} → {}",
                tr(self.settings.language, "Seek queued", "Đã hẹn tua"),
                format_duration(position.as_secs())
            );
            return;
        }
        if let Some(player) = &mut self.player {
            match player.seek(position) {
                Ok(()) => {
                    if self.video_url.is_some() && !player.is_paused() {
                        self.start_video(position);
                    }
                }
                Err(err) => {
                    self.status = format!(
                        "{}: {err}",
                        tr(self.settings.language, "Seek failed", "Tua thất bại")
                    )
                }
            }
        }
    }

    fn start_playback(&mut self, track: Track, path: &std::path::Path) {
        let result = match &mut self.player {
            Some(player) => player.play_file(path),
            None => {
                self.status = tr(
                    self.settings.language,
                    "No audio output available",
                    "Không có thiết bị âm thanh",
                )
                .to_owned();
                return;
            }
        };
        self.after_playback_started(track, result);
    }

    fn start_streaming(&mut self, track: Track, urls: StreamUrls) {
        let mut track = track;
        // Streamed tracks may have no duration in the list metadata (live,
        // podcasts); yt-dlp knows it, so the seek bar can still work.
        if track.duration.is_none()
            && let Some(secs) = urls.duration
        {
            track.duration = Some(secs.round() as u64);
        }
        self.video_url = urls.video.clone();
        let result = match &mut self.player {
            Some(player) => player.play_stream(&urls.audio, Duration::ZERO),
            None => {
                self.status = tr(
                    self.settings.language,
                    "No audio output available",
                    "Không có thiết bị âm thanh",
                )
                .to_owned();
                return;
            }
        };
        if result.is_ok() {
            self.start_video(Duration::ZERO);
        }
        self.after_playback_started(track, result);
    }

    /// Start (or restart) the video decoder at `offset`, if this track has a
    /// video stream and video playback is enabled. Only runs in the theatre
    /// view, so normal browsing does not spend CPU decoding video.
    fn start_video(&mut self, offset: Duration) {
        self.stop_video();
        if self.view != View::NowPlaying || !self.settings.video_enabled || self.background {
            return;
        }
        let Some(url) = self.video_url.clone() else {
            return;
        };
        let ctx = self.repaint.clone();
        match VideoStream::open_mapped(
            &url,
            offset,
            self.settings.video_hwaccel,
            video_converter(),
            move || {
                // egui schedules two passes for a zero delay. One is enough for a decoded frame.
                ctx.request_repaint_after(Duration::from_millis(1));
            },
        ) {
            Ok(stream) => self.video = Some(stream),
            Err(err) => {
                // Keep audio running; a missing video stream is not fatal.
                self.video_url = None;
                self.status = format!(
                    "{}: {err}",
                    tr(
                        self.settings.language,
                        "Video unavailable",
                        "Video không khả dụng"
                    )
                );
            }
        }
    }

    fn set_video_enabled(&mut self, enabled: bool) {
        self.settings.video_enabled = enabled;
        self.save_settings();
        let player = self.player.as_ref();
        if !enabled {
            self.stop_video();
        } else if !player.is_some_and(Player::is_paused) {
            // While paused, resuming starts the video.
            let position = player.and_then(Player::position).unwrap_or_default();
            self.start_video(position);
        }
    }

    fn stop_video(&mut self) {
        self.video = None;
        self.video_texture = None;
    }

    fn after_playback_started(&mut self, track: Track, result: Result<(), PlayerError>) {
        match result {
            Ok(()) => {
                if let Some(player) = &mut self.player {
                    player.set_duration(track.duration.map(Duration::from_secs));
                }
                self.status = format!(
                    "{} {} — {}",
                    tr(self.settings.language, "Playing", "Đang phát"),
                    track.title,
                    track.artist
                );
                self.now_playing = Some(track.clone());
                self.finished_handled = false;
                self.stream_retried = false;
                self.finish_listen();
                if self.settings.history_enabled {
                    self.habits.start(track.clone());
                }
                self.seek_seconds = 0.0;

                // A seek made while this track was loading lands here.
                if let Some(position) = self.pending_seek.take() {
                    let seek_result = self.player.as_mut().map(|player| player.seek(position));
                    match seek_result {
                        Some(Ok(())) => {
                            self.seek_seconds = position.as_secs_f32();
                            let playing = self
                                .player
                                .as_ref()
                                .is_some_and(|player| !player.is_paused());
                            if playing && self.video_url.is_some() {
                                self.start_video(position);
                            }
                        }
                        Some(Err(err)) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Seek failed", "Tua thất bại")
                            )
                        }
                        None => {}
                    }
                }

                self.lyrics = None;
                self.plain_lyrics = None;
                self.skip_segments = SkipSegments::default();
                self.related.clear();
                self.wait_for_related = false;
                self.related_loading = false;
                if self.settings.autoplay {
                    self.related_loading = true;
                    self.worker.send(Command::FetchRelated(track.clone()));
                }
                if self.settings.lyrics_enabled {
                    self.lyrics_loading = true;
                    self.worker.send(Command::FetchLyrics(track.clone()));
                }
                if self.settings.sponsorblock_enabled {
                    self.worker.send(Command::FetchSkipSegments(track.clone()));
                }

                self.settings.last_track = Some(track);
                self.save_settings();
                self.prefetch_next();
            }
            Err(err) => {
                self.status = format!(
                    "{}: {err}",
                    tr(self.settings.language, "Playback failed", "Phát thất bại")
                );
                self.finished_handled = true;
            }
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.worker.try_recv() {
            match event {
                Event::SearchDone(result) => {
                    self.searching = false;
                    match result {
                        Ok(tracks) => {
                            self.status = format!(
                                "{} {}",
                                tracks.len(),
                                tr(self.settings.language, "results", "kết quả")
                            );
                            // egui caches every cover forever; visible ones just reload.
                            ctx.forget_all_images();
                            self.search_results = tracks;
                        }
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Search failed", "Tìm kiếm thất bại")
                            )
                        }
                    }
                }
                Event::TrackReady { track, result } => {
                    let is_current = self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.id == track.id);
                    if !is_current {
                        continue;
                    }
                    self.pending = None;
                    match result {
                        Ok(path) => self.start_playback(track, &path),
                        Err(err) => {
                            self.status = format!(
                                "{} {}: {err}",
                                tr(self.settings.language, "Could not load", "Không tải được"),
                                track.title
                            );
                            self.finished_handled = true;
                        }
                    }
                }
                Event::StreamReady { track, result } => {
                    let is_current = self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.id == track.id);
                    if !is_current {
                        continue;
                    }
                    self.pending = None;
                    match result {
                        Ok(urls) => self.start_streaming(track, urls),
                        Err(err) => {
                            if self.tools_checked_at.elapsed() > Duration::from_secs(3600) {
                                self.check_tools();
                            }
                            self.status = format!(
                                "{} {}: {err}",
                                tr(
                                    self.settings.language,
                                    "Could not stream",
                                    "Không phát được"
                                ),
                                track.title
                            );
                            self.finished_handled = true;
                        }
                    }
                }
                Event::Prefetched { track, urls } => {
                    if self.prefetching.as_ref() != Some(&track.id) {
                        continue;
                    }
                    self.prefetching = None;
                    // Keep it only if that track is still next in the queue.
                    if let Some(urls) = urls
                        && self.upcoming().is_some_and(|next| next.id == track.id)
                    {
                        self.prefetched = Some((track.id, urls, Instant::now()));
                    }
                }
                Event::LyricsReady { track, result } => {
                    if self.now_playing.as_ref().map(|t| &t.id) != Some(&track.id) {
                        continue;
                    }
                    self.lyrics_loading = false;
                    match result {
                        Ok(Some(response)) => {
                            self.lyrics = response
                                .synced
                                .as_deref()
                                .map(parse_lrc)
                                .filter(|lyrics| !lyrics.is_empty());
                            self.plain_lyrics = response.plain;
                        }
                        Ok(None) => {
                            self.lyrics = None;
                            self.plain_lyrics = None;
                        }
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Lyrics failed", "Tải lời thất bại")
                            )
                        }
                    }
                }
                Event::SkipSegmentsReady { track, result } => {
                    if self.now_playing.as_ref().map(|t| &t.id) != Some(&track.id) {
                        continue;
                    }
                    match result {
                        Ok(segments) => self.skip_segments = segments,
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(
                                    self.settings.language,
                                    "SponsorBlock failed",
                                    "SponsorBlock thất bại"
                                )
                            )
                        }
                    }
                }
                Event::RelatedReady { track, result } => {
                    if self.now_playing.as_ref().map(|t| &t.id) != Some(&track.id) {
                        continue;
                    }
                    self.related_loading = false;
                    match result {
                        Ok(tracks) => {
                            // egui caches every cover forever; visible ones just reload.
                            ctx.forget_all_images();
                            self.related = if self.settings.history_enabled {
                                self.habits.taste().rank(tracks, &track.id)
                            } else {
                                tracks
                            };
                            if self.wait_for_related {
                                self.advance_next();
                            } else {
                                self.prefetch_next();
                            }
                        }
                        Err(err) => {
                            self.wait_for_related = false;
                            self.status = format!(
                                "{}: {err}",
                                tr(
                                    self.settings.language,
                                    "Autoplay unavailable",
                                    "Tự phát không khả dụng"
                                )
                            );
                        }
                    }
                }
                Event::Downloaded { track, result } => {
                    if self.downloading.as_deref() == Some(track.id.as_str()) {
                        self.downloading = None;
                    }
                    match result {
                        Ok(path) => {
                            self.status = format!(
                                "{} {} → {}",
                                tr(self.settings.language, "Saved", "Đã lưu"),
                                track.title,
                                path.display()
                            )
                        }
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Download failed", "Tải về thất bại")
                            )
                        }
                    }
                }
                Event::UpdateChecked { manual, result } => {
                    self.checking_update = false;
                    let lang = self.settings.language;
                    match result {
                        Ok(check) => {
                            if let Some(minimum) = check.minimum {
                                let required =
                                    update::requires_update(env!("CARGO_PKG_VERSION"), &minimum);
                                if (required || self.required_version.is_some())
                                    && let Err(err) = update::save_policy(
                                        &config_dir().join("min-version"),
                                        &minimum,
                                    )
                                {
                                    self.update_error = Some(err.to_string());
                                }
                                if required && self.required_version.is_none() {
                                    self.stop();
                                    self.wait_for_related = false;
                                    self.play_after_import = false;
                                    self.update_mpris();
                                    if self.background {
                                        self.show_window(ctx);
                                    }
                                }
                                self.required_version = required.then_some(minimum);
                            }
                            self.update = check.release.filter(|release| {
                                self.required_version
                                    .as_ref()
                                    .map_or(manual || self.settings.check_updates, |min| {
                                        !update::requires_update(&release.version, min)
                                    })
                            });
                            if manual && self.update.is_none() && self.required_version.is_none() {
                                self.status = tr(
                                    lang,
                                    "You have the latest version",
                                    "Bạn đang dùng bản mới nhất",
                                )
                                .to_owned();
                            }
                        }
                        Err(err) if manual || self.required_version.is_some() => {
                            self.status = format!(
                                "{}: {err}",
                                tr(lang, "Update check failed", "Không kiểm tra được bản mới")
                            );
                            self.update_error = Some(self.status.clone());
                        }
                        // Being offline at startup is not worth a message.
                        Err(_) => {}
                    }
                }
                Event::UpdateInstalled(result) => {
                    self.updating = false;
                    match result.and_then(|exe| update::restart(&exe).map_err(|e| e.to_string())) {
                        Ok(()) => {
                            self.quitting = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Update failed", "Cập nhật thất bại")
                            );
                            self.update_error = Some(self.status.clone());
                        }
                    }
                }
                Event::ToolsChecked {
                    missing,
                    yt_dlp,
                    updated,
                } => {
                    self.checking_tools = false;
                    self.missing_tools = missing;
                    self.yt_dlp_version = yt_dlp;
                    let lang = self.settings.language;
                    match updated {
                        Ok(Some(version)) => {
                            self.status = format!(
                                "{} {version}",
                                tr(lang, "yt-dlp updated to", "Đã cập nhật yt-dlp lên")
                            );
                        }
                        Ok(None) => {}
                        // Playback goes on with the version there is.
                        Err(err) if self.yt_dlp_version.is_none() => {
                            self.status = format!(
                                "{}: {err}",
                                tr(lang, "Could not download yt-dlp", "Không tải được yt-dlp")
                            );
                        }
                        Err(_) => {}
                    }
                }
                Event::DiscoverReady(tracks) => {
                    self.habits.discover = tracks;
                    self.refresh_personal(false);
                }
                Event::HomeReady(result) => {
                    self.home_loading = false;
                    match result {
                        Ok(shelves) => {
                            self.home = shelves;
                            self.home_error = None;
                        }
                        Err(err) => self.home_error = Some(err),
                    }
                }
                Event::PlaylistImported(result) => {
                    self.importing = false;
                    match result {
                        Ok(tracks) if tracks.is_empty() => {
                            self.play_after_import = false;
                            self.status = tr(
                                self.settings.language,
                                "Playlist is empty",
                                "Danh sách phát trống",
                            )
                            .to_owned();
                        }
                        Ok(tracks) => {
                            self.status = format!(
                                "{} {} {}",
                                tr(self.settings.language, "Imported", "Đã nhập"),
                                tracks.len(),
                                tr(self.settings.language, "tracks", "bài")
                            );
                            self.queue.set_tracks(tracks);
                            if std::mem::take(&mut self.play_after_import) {
                                self.play_index(0);
                            }
                            self.save_settings();
                        }
                        Err(err) => {
                            self.play_after_import = false;
                            self.status = format!(
                                "{}: {err}",
                                tr(self.settings.language, "Import failed", "Nhập thất bại")
                            );
                        }
                    }
                }
            }
        }
    }

    fn auto_advance(&mut self) {
        let Some(player) = &self.player else {
            return;
        };
        if !player.is_finished() || self.finished_handled || self.pending.is_some() {
            return;
        }
        let position = player.position().unwrap_or_default();
        let streaming = player.is_streaming();
        self.finished_handled = true;

        // Repeat one loops inside the player: restarting the current stream
        // avoids a fresh yt-dlp lookup on every pass.
        if self.queue.repeat() == RepeatMode::One {
            // Each pass is a listen of its own.
            self.finish_listen();
            if self.settings.history_enabled
                && let Some(track) = self.now_playing.clone()
            {
                self.habits.start(track);
            }
            if let Some(player) = &mut self.player
                && player.seek(Duration::ZERO).is_ok()
            {
                self.finished_handled = false;
                self.status = tr(
                    self.settings.language,
                    "Repeating track",
                    "Đang lặp lại bài",
                )
                .to_owned();
                return;
            }
        }

        // A stream that dies mid-track is usually a dropped connection, not
        // the end of the song: resume it once from where it stopped.
        if streaming
            && !self.stream_retried
            && let Some(total) = self.now_playing.as_ref().and_then(|track| track.duration)
        {
            let total = Duration::from_secs(total);
            if position + Duration::from_secs(5) < total {
                self.stream_retried = true;
                let resume = position.saturating_sub(Duration::from_secs(3));
                if let Some(player) = &mut self.player
                    && player.replay_stream(resume).is_ok()
                {
                    self.finished_handled = false;
                    self.status = tr(
                        self.settings.language,
                        "Stream interrupted, resuming…",
                        "Mất kết nối, đang phát tiếp…",
                    )
                    .to_owned();
                    return;
                }
            }
        }

        let died = position < Duration::from_secs(3)
            && self
                .now_playing
                .as_ref()
                .is_some_and(|track| track.duration.is_none_or(|secs| secs > 10));
        self.failed_in_a_row = if died { self.failed_in_a_row + 1 } else { 0 };
        if self.failed_in_a_row >= 3 {
            // Skipping on would only run through the whole queue.
            self.failed_in_a_row = 0;
            self.status = tr(
                self.settings.language,
                "Three tracks in a row would not play. Check the connection or try later.",
                "3 bài liên tiếp không phát được. Kiểm tra mạng hoặc thử lại sau.",
            )
            .to_owned();
            self.check_tools();
            return;
        }
        self.advance_next();
    }

    fn sponsorblock_tick(&mut self) {
        if !self.settings.sponsorblock_enabled || self.skip_segments.is_empty() {
            return;
        }
        let Some(position) = self.player.as_ref().and_then(Player::position) else {
            return;
        };
        let secs = position.as_secs_f64();
        if let Some(end) = self.skip_segments.skip_to(secs)
            && end > secs + 0.5
        {
            self.seek(Duration::from_secs_f64(end));
            self.status = format!(
                "{} → {}",
                tr(
                    self.settings.language,
                    "Skipped sponsor segment",
                    "Đã bỏ qua đoạn tài trợ"
                ),
                format_duration(end as u64)
            );
        }
    }

    fn handle_mpris(&mut self) {
        for command in self.mpris.poll() {
            match command {
                MprisCommand::Play => {
                    if self.player.as_ref().is_some_and(Player::is_paused) {
                        self.toggle_pause();
                    }
                }
                MprisCommand::Pause => {
                    if self
                        .player
                        .as_ref()
                        .is_some_and(|player| player.has_track() && !player.is_paused())
                    {
                        self.toggle_pause();
                    }
                }
                MprisCommand::Toggle => self.toggle_pause(),
                MprisCommand::Next => self.advance_next(),
                MprisCommand::Previous => self.advance_prev(),
                MprisCommand::Stop => self.stop(),
                MprisCommand::SeekBy(delta) => {
                    let current = self
                        .player
                        .as_ref()
                        .and_then(Player::position)
                        .unwrap_or_default();
                    let target = (current.as_secs_f64() + delta).max(0.0);
                    self.seek(Duration::from_secs_f64(target));
                }
                MprisCommand::SetPosition(position) => self.seek(position),
                MprisCommand::SetVolume(volume) => self.set_volume(volume as f32),
            }
        }
    }

    fn update_mpris(&mut self) {
        let playback = match &self.player {
            Some(player) if player.has_track() && !player.is_finished() => {
                if player.is_paused() {
                    Playback::Paused
                } else {
                    Playback::Playing
                }
            }
            _ => Playback::Stopped,
        };
        let position = self
            .player
            .as_ref()
            .and_then(Player::position)
            .unwrap_or_default();
        self.mpris.update(
            self.now_playing.as_ref(),
            playback,
            position,
            self.settings.volume,
        );
    }

    fn apply_eq(&mut self) {
        let result = match &mut self.player {
            Some(player) => player.set_eq(self.settings.eq_enabled, self.settings.eq_gains),
            None => Ok(()),
        };
        if let Err(err) = result {
            self.status = format!(
                "{}: {err}",
                tr(
                    self.settings.language,
                    "Equalizer failed",
                    "Bộ chỉnh âm lỗi"
                )
            );
        }
        self.save_settings();
    }

    fn apply_speed(&mut self) {
        let result = match &mut self.player {
            Some(player) => player.set_speed(self.settings.playback_speed),
            None => Ok(()),
        };
        if let Err(err) = result {
            self.status = format!(
                "{}: {err}",
                tr(
                    self.settings.language,
                    "Speed change failed",
                    "Đổi tốc độ lỗi"
                )
            );
        }
        self.save_settings();
    }

    fn set_volume(&mut self, volume: f32) {
        self.settings.volume = volume.clamp(0.0, 1.0);
        self.muted = self.settings.volume <= 0.0;
        if let Some(player) = &mut self.player {
            player.set_volume(self.settings.volume);
        }
        self.save_settings();
    }

    fn toggle_mute(&mut self) {
        if self.muted {
            self.set_volume(self.volume_before_mute);
        } else {
            self.volume_before_mute = self.settings.volume;
            self.set_volume(0.0);
        }
    }

    fn toggle_shuffle(&mut self) {
        self.settings.shuffle = !self.settings.shuffle;
        if self.settings.shuffle {
            self.queue.shuffle_upcoming();
        } else {
            self.queue.unshuffle();
        }
        self.status = if self.settings.shuffle {
            tr(self.settings.language, "Shuffle on", "Trộn bài: bật").to_owned()
        } else {
            tr(self.settings.language, "Shuffle off", "Trộn bài: tắt").to_owned()
        };
        self.save_settings();
    }

    fn cycle_repeat(&mut self) {
        let next = self.queue.repeat().cycle();
        self.queue.set_repeat(next);
        self.settings.repeat = next;
        self.save_settings();
    }

    fn seek_relative(&mut self, delta: f64) {
        let current = self
            .player
            .as_ref()
            .and_then(Player::position)
            .unwrap_or_default();
        let target = (current.as_secs_f64() + delta).max(0.0);
        self.seek(Duration::from_secs_f64(target));
    }

    fn sleep_tick(&mut self) {
        let Some(deadline) = self.sleep_deadline else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        self.sleep_deadline = None;
        if self.player.as_ref().is_some_and(Player::has_track)
            && self.player.as_ref().is_some_and(|p| !p.is_paused())
        {
            self.toggle_pause();
        }
        self.status = tr(
            self.settings.language,
            "Sleep timer: paused",
            "Hẹn giờ: đã tạm dừng",
        )
        .to_owned();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (
            space,
            next,
            prev,
            vol_up,
            vol_down,
            left,
            right,
            mute,
            shuffle,
            repeat,
            focus,
            escape,
            theatre,
        ) = ctx.input(|input| {
            let command = input.modifiers.command;
            (
                input.key_pressed(egui::Key::Space),
                input.key_pressed(egui::Key::ArrowRight) && command,
                input.key_pressed(egui::Key::ArrowLeft) && command,
                input.key_pressed(egui::Key::ArrowUp) && command,
                input.key_pressed(egui::Key::ArrowDown) && command,
                input.key_pressed(egui::Key::ArrowLeft) && !command,
                input.key_pressed(egui::Key::ArrowRight) && !command,
                input.key_pressed(egui::Key::M),
                input.key_pressed(egui::Key::S),
                input.key_pressed(egui::Key::R),
                input.key_pressed(egui::Key::F) && command,
                input.key_pressed(egui::Key::Escape),
                input.key_pressed(egui::Key::V) && !command,
            )
        });
        if space {
            self.toggle_pause();
        }
        if next {
            self.advance_next();
        }
        if prev {
            self.advance_prev();
        }
        if vol_up {
            self.set_volume(self.settings.volume + 0.05);
        }
        if vol_down {
            self.set_volume(self.settings.volume - 0.05);
        }
        if left {
            self.seek_relative(-5.0);
        }
        if right {
            self.seek_relative(5.0);
        }
        if mute {
            self.toggle_mute();
        }
        if shuffle {
            self.toggle_shuffle();
        }
        if repeat {
            self.cycle_repeat();
        }
        if focus {
            self.switch_view(View::Search);
            self.focus_search = true;
        }
        if escape && self.view == View::NowPlaying {
            self.go_back();
            if self.view == View::NowPlaying {
                self.switch_view(View::Home);
            }
        }
        if theatre {
            if self.view == View::NowPlaying {
                self.go_back();
                if self.view == View::NowPlaying {
                    self.switch_view(View::Home);
                }
            } else if self.now_playing.is_some() {
                self.switch_view(View::NowPlaying);
            }
        }
    }

    // --- ui ----------------------------------------------------------------

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        ui.horizontal_centered(|ui| {
            theme::brand(ui);
            ui.add_space((SIDEBAR_WIDTH - ui.min_rect().width()).max(8.0));
            if ui
                .add_enabled(
                    !self.view_history.is_empty(),
                    egui::Button::new(egui::RichText::new("←").size(16.0)).frame(false),
                )
                .on_hover_text(tr(lang, "Back", "Quay lại"))
                .clicked()
            {
                self.go_back();
            }
            if ui
                .add_enabled(
                    !self.view_forward.is_empty(),
                    egui::Button::new(egui::RichText::new("→").size(16.0)).frame(false),
                )
                .on_hover_text(tr(lang, "Forward", "Tiến tới"))
                .clicked()
            {
                self.go_forward();
            }
            ui.add_space(8.0);

            let width = (ui.available_width() - 120.0).clamp(140.0, 440.0);
            let search = egui::Frame::new()
                .fill(theme::CARD)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("🔍").color(theme::MUTED));
                    ui.add_sized(
                        [width, 22.0],
                        egui::TextEdit::singleline(&mut self.search_query)
                            .frame(false)
                            .hint_text(tr(
                                lang,
                                "Search songs, artists…  (Ctrl+F)",
                                "Tìm bài hát, nghệ sĩ…  (Ctrl+F)",
                            )),
                    )
                });
            let response = search.inner;
            if std::mem::take(&mut self.focus_search) {
                response.request_focus();
            }
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if enter && !self.searching {
                self.start_search();
            }
            if self.searching {
                ui.spinner();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, "⚙", self.show_settings, tr(lang, "Settings", "Cài đặt"))
                    .clicked()
                {
                    self.show_settings = !self.show_settings;
                }
                if self.updating {
                    ui.spinner();
                } else if let Some(release) = &self.update {
                    let label = format!("⬇ {} {}", tr(lang, "Update", "Cập nhật"), release.version);
                    let button = egui::Button::new(egui::RichText::new(label).color(theme::BG))
                        .fill(theme::ACCENT);
                    let tip = tr(
                        lang,
                        "Download, then restart Oxitune",
                        "Tải về rồi mở lại Oxitune",
                    );
                    if ui.add(button).on_hover_text(tip).clicked() {
                        self.install_update();
                    }
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        for (view, glyph, label) in [
            (View::Home, "🏠", tr(lang, "Home", "Trang chủ")),
            (View::Search, "🔍", tr(lang, "Search", "Tìm kiếm")),
            (View::NowPlaying, "▶", tr(lang, "Player", "Trình phát")),
        ] {
            let (rect, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
            theme::paint_row(ui, rect, response.hovered(), self.view == view);
            ui.painter().text(
                egui::pos2(rect.min.x + 22.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(17.0),
                theme::TEXT,
            );
            theme::text_centered(
                ui,
                egui::pos2(rect.min.x + 48.0, rect.center().y),
                label,
                14.5,
                theme::TEXT,
                (rect.width() - 56.0).max(40.0),
            );
            if response.clicked() {
                self.switch_view(view);
            }
        }
        ui.add_space(8.0);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("sidebar-bottom")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.playlists_ui(ui);
                ui.add_space(8.0);
                self.import_ui(ui);
            });
    }

    fn import_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        theme::section(ui, tr(lang, "Import playlist", "Nhập danh sách phát"));
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let width = (ui.available_width() - 90.0).max(100.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.import_url)
                    .hint_text(tr(
                        lang,
                        "YouTube playlist URL…",
                        "Dán link playlist YouTube…",
                    ))
                    .desired_width(width),
            );
            if ui
                .add_enabled(
                    !self.importing && !self.import_url.trim().is_empty(),
                    egui::Button::new(tr(lang, "Import", "Nhập")),
                )
                .clicked()
            {
                self.importing = true;
                self.status = tr(
                    self.settings.language,
                    "Importing playlist…",
                    "Đang nhập danh sách phát…",
                )
                .to_owned();
                self.worker
                    .send(Command::ImportPlaylist(self.import_url.trim().to_owned()));
            }
            if self.importing {
                ui.spinner();
            }
        });
    }

    fn playlists_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        theme::section(ui, tr(lang, "Playlists", "Danh sách phát"));

        let entries: Vec<(String, usize)> = self
            .library
            .playlists()
            .iter()
            .map(|playlist| (playlist.name.clone(), playlist.tracks.len()))
            .collect();

        let mut to_load = None;
        let mut to_delete = None;
        let mut to_add = None;
        let current_track = self.queue.current().cloned();

        if entries.is_empty() {
            ui.label(theme::small(tr(
                lang,
                "Save the current playback to reuse it later.",
                "Lưu bản đang phát để dùng lại sau.",
            )));
        }

        for (name, count) in &entries {
            let (rect, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            theme::paint_row(ui, rect, response.hovered(), false);
            theme::text(
                ui,
                egui::pos2(rect.min.x + 8.0, rect.center().y),
                name,
                13.0,
                theme::TEXT,
                (rect.width() - 96.0).max(40.0),
            );
            ui.painter().text(
                egui::pos2(rect.max.x - 62.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                format!("{count}"),
                egui::FontId::proportional(11.0),
                theme::MUTED,
            );

            let add_rect = egui::Rect::from_center_size(
                egui::pos2(rect.max.x - 40.0, rect.center().y),
                egui::Vec2::splat(22.0),
            );
            let del_rect = egui::Rect::from_center_size(
                egui::pos2(rect.max.x - 16.0, rect.center().y),
                egui::Vec2::splat(22.0),
            );
            let add = ui
                .put(
                    add_rect,
                    egui::Button::new(egui::RichText::new("+").size(13.0)).frame(false),
                )
                .on_hover_text(tr(lang, "Add current track", "Thêm bài đang phát"));
            let del = ui
                .put(
                    del_rect,
                    egui::Button::new(egui::RichText::new("✕").size(11.0)).frame(false),
                )
                .on_hover_text(tr(lang, "Delete playlist", "Xoá danh sách phát"));

            if del.clicked() {
                to_delete = Some(name.clone());
            } else if add.clicked() && current_track.is_some() {
                to_add = Some(name.clone());
            } else if response.clicked() {
                to_load = Some(name.clone());
            }
        }

        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let width = (ui.available_width() - 82.0).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.playlist_name)
                    .hint_text(tr(lang, "Playlist name…", "Tên danh sách phát…"))
                    .desired_width(width),
            );
            let can_save = !self.playlist_name.trim().is_empty() && !self.queue.is_empty();
            if ui
                .add_enabled(can_save, egui::Button::new(tr(lang, "Save", "Lưu")))
                .on_hover_text(tr(
                    lang,
                    "Save the current playback as a playlist",
                    "Lưu bản đang phát thành danh sách phát",
                ))
                .clicked()
            {
                self.library.save(Playlist::with_tracks(
                    self.playlist_name.trim(),
                    self.queue.tracks().to_vec(),
                ));
                self.save_library();
            }
        });

        if let (Some(name), Some(track)) = (to_add, current_track) {
            let mut playlist = self
                .library
                .get(&name)
                .cloned()
                .unwrap_or_else(|| Playlist::new(&name));
            if playlist
                .tracks
                .iter()
                .any(|existing| existing.id == track.id)
            {
                self.status = format!(
                    "{} {name}",
                    tr(
                        self.settings.language,
                        "Already in playlist",
                        "Đã có trong danh sách"
                    )
                );
            } else {
                playlist.tracks.push(track);
                self.library.save(playlist);
                self.save_library();
                self.status = format!(
                    "{} {name}",
                    tr(
                        self.settings.language,
                        "Added to playlist",
                        "Đã thêm vào danh sách"
                    )
                );
            }
        }

        if let Some(name) = to_load {
            let tracks = self
                .library
                .get(&name)
                .map(|playlist| playlist.tracks.clone());
            if let Some(tracks) = tracks {
                self.queue.set_tracks(tracks);
                self.save_settings();
                self.status = format!(
                    "{} {name}",
                    tr(self.settings.language, "Loaded playlist", "Đã mở danh sách")
                );
            }
        }
        if let Some(name) = to_delete {
            self.library.remove(&name);
            self.save_library();
        }
    }

    fn lyrics_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        if self.lyrics_loading {
            ui.spinner();
        }

        let position = self
            .player
            .as_ref()
            .and_then(Player::position)
            .unwrap_or_default();

        egui::ScrollArea::vertical()
            .id_salt("lyrics")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(lyrics) = &self.lyrics {
                    let active = lyrics.active_line(position);
                    ui.add_space(8.0);
                    for (index, line) in lyrics.lines().iter().enumerate() {
                        let text = if line.text.is_empty() {
                            "♪"
                        } else {
                            line.text.as_str()
                        };
                        let is_active = active == Some(index);
                        let rich = if is_active {
                            egui::RichText::new(text)
                                .size(15.0)
                                .strong()
                                .color(theme::ACCENT)
                        } else {
                            let color = if active.is_some_and(|active| index < active) {
                                theme::DIM
                            } else {
                                theme::MUTED
                            };
                            egui::RichText::new(text).size(13.5).color(color)
                        };
                        let response = ui.add(egui::Label::new(rich).wrap());
                        ui.add_space(7.0);
                        if is_active {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                } else if let Some(plain) = &self.plain_lyrics {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(plain).size(13.5).color(theme::MUTED));
                } else {
                    ui.add_space(26.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(if self.now_playing.is_some() {
                                tr(lang, "No lyrics for this track", "Không có lời cho bài này")
                            } else {
                                tr(lang, "Lyrics appear here", "Lời bài hát sẽ hiện ở đây")
                            })
                            .color(theme::MUTED),
                        );
                    });
                }
            });
    }

    fn open_home_item(&mut self, item: HomeItem) {
        match item {
            HomeItem::Mix {
                seed,
                title,
                subtitle,
                thumbnail,
            } => {
                // Cards of the personal shelves carry shortened labels.
                let track = self.habits.track(&seed).unwrap_or(Track {
                    id: seed,
                    title,
                    artist: subtitle,
                    album: None,
                    duration: None,
                    thumbnail,
                });
                self.play_track(track);
            }
            HomeItem::Playlist { id, title, .. } if !self.importing => {
                self.play_after_import = true;
                self.importing = true;
                self.status = format!(
                    "{} {title}…",
                    tr(self.settings.language, "Opening", "Đang mở")
                );
                self.worker.send(Command::ImportPlaylist(format!(
                    "https://music.youtube.com/playlist?list={id}"
                )));
            }
            HomeItem::Playlist { .. } => {}
        }
    }

    fn home_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        ui.horizontal(|ui| {
            ui.label(theme::heading(tr(lang, "Home", "Trang chủ")));
            if self.home_loading {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(tr(lang, "Refresh", "Làm mới")).size(12.0),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    self.home_loading = true;
                    self.home_error = None;
                    self.worker.send(Command::FetchHome);
                    self.refresh_personal(true);
                }
            });
        });

        let chips = [
            "Top hits",
            "Nhạc Việt",
            "Chill",
            "Lofi",
            "K-Pop",
            "EDM",
            "Rock",
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for chip in chips {
                let button = egui::Button::new(egui::RichText::new(chip).size(13.0))
                    .fill(theme::CARD)
                    .corner_radius(8.0)
                    .min_size(egui::vec2(0.0, 32.0));
                if ui.add(button).clicked() {
                    self.search_query = chip.to_owned();
                    self.start_search();
                }
            }
        });
        ui.add_space(4.0);

        if let Some(error) = self.home_error.clone() {
            ui.label(
                egui::RichText::new(format!(
                    "{}: {error}",
                    tr(
                        lang,
                        "Could not load YouTube Music home",
                        "Không tải được trang chủ YouTube Music"
                    )
                ))
                .color(theme::DANGER),
            );
            if ui.button(tr(lang, "Retry", "Thử lại")).clicked() {
                self.home_loading = true;
                self.home_error = None;
                self.worker.send(Command::FetchHome);
            }
        }
        if self.home.is_empty() {
            if self.home_loading {
                ui.label(theme::small(tr(
                    lang,
                    "Loading YouTube Music home…",
                    "Đang tải trang chủ YouTube Music…",
                )));
            }
            // The history shelves work offline.
            if self.personal.is_empty() {
                return;
            }
        }

        let mut opened = None;
        const CARD_W: f32 = 160.0;
        const ART_H: f32 = 160.0;
        egui::ScrollArea::vertical()
            .id_salt("home-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for shelf in self.personal.iter().chain(&self.home) {
                    ui.add_space(14.0);
                    // Arrows, not a scroll bar: egui pins the bar of a shelf
                    // that is only partly in view to the bottom of the page.
                    let mut page = 0.0;
                    ui.horizontal(|ui| {
                        ui.label(theme::heading(&shelf.title));
                        let width = ui.max_rect().width();
                        let cards = shelf.items.len() as f32 * (CARD_W + 20.0) - 20.0;
                        if cards <= width {
                            return;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let next = tr(lang, "Next", "Xem tiếp");
                            if theme::icon_button(ui, "→", false, next).clicked() {
                                page = -width;
                            }
                            let back = tr(lang, "Back", "Quay lại");
                            if theme::icon_button(ui, "←", false, back).clicked() {
                                page = width;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    // YouTube-style horizontal carousel for each shelf.
                    egui::ScrollArea::horizontal()
                        .id_salt(format!("shelf-{}", shelf.title))
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            if page != 0.0 {
                                ui.scroll_with_delta(egui::vec2(page, 0.0));
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 20.0;
                                for item in &shelf.items {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(CARD_W, ART_H + 48.0),
                                        egui::Sense::click(),
                                    );
                                    if !ui.is_rect_visible(rect) {
                                        continue;
                                    }
                                    let art = egui::Rect::from_min_size(
                                        rect.min,
                                        egui::vec2(CARD_W, ART_H),
                                    );
                                    theme::paint_cover(ui, art, item.thumbnail(), item.title());
                                    if response.hovered() {
                                        ui.painter().circle_filled(
                                            art.center(),
                                            18.0,
                                            egui::Color32::from_black_alpha(170),
                                        );
                                        theme::paint_play(ui, art.center(), 15.0, theme::TEXT);
                                    }
                                    theme::text(
                                        ui,
                                        egui::pos2(rect.min.x, art.max.y + 7.0),
                                        item.title(),
                                        12.5,
                                        theme::TEXT,
                                        CARD_W,
                                    );
                                    theme::text(
                                        ui,
                                        egui::pos2(rect.min.x, art.max.y + 25.0),
                                        item.subtitle(),
                                        11.0,
                                        theme::MUTED,
                                        CARD_W,
                                    );
                                    if response.clicked() {
                                        opened = Some(item.clone());
                                    }
                                }
                            });
                        });
                }
            });
        if let Some(item) = opened {
            self.open_home_item(item);
        }
    }

    fn up_next_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        if self.related.is_empty() {
            if self.related_loading {
                ui.spinner();
            } else {
                ui.label(theme::small(tr(
                    lang,
                    "Suggestions appear once a song plays.",
                    "Gợi ý sẽ hiện khi bắt đầu phát một bài.",
                )));
            }
            return;
        }
        let mut play = None;
        egui::ScrollArea::vertical()
            .id_salt("up-next")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for track in &self.related {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 56.0),
                        egui::Sense::click(),
                    );
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    theme::paint_row(ui, rect, response.hovered(), false);
                    theme::track_row(ui, rect, track, &track.artist, 48.0);
                    ui.painter().text(
                        egui::pos2(rect.max.x - 8.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        track.duration_label(),
                        egui::FontId::proportional(12.0),
                        theme::MUTED,
                    );
                    if response.clicked() {
                        play = Some(track.clone());
                    }
                }
            });
        if let Some(track) = play {
            self.play_track(track);
        }
    }

    /// Right column of the player page, tabbed like YouTube Music.
    fn player_side_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        ui.horizontal(|ui| {
            for (lyrics, label) in [
                (false, tr(lang, "UP NEXT", "TIẾP THEO")),
                (true, tr(lang, "LYRICS", "LỜI BÀI HÁT")),
            ] {
                if theme::tab(ui, label, self.show_lyrics_tab == lyrics).clicked() {
                    self.show_lyrics_tab = lyrics;
                }
            }
        });
        ui.separator();
        if self.show_lyrics_tab {
            self.lyrics_panel(ui);
        } else {
            self.up_next_ui(ui);
        }
    }

    fn results_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        ui.horizontal(|ui| {
            ui.label(theme::heading(tr(
                lang,
                "Search results",
                "Kết quả tìm kiếm",
            )));
            if !self.search_results.is_empty() {
                ui.label(theme::small(format!(
                    "{} {}",
                    self.search_results.len(),
                    tr(lang, "tracks", "bài")
                )));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.search_results.is_empty()
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(tr(lang, "Play all", "Phát tất cả")).size(12.0),
                            )
                            .frame(false),
                        )
                        .clicked()
                {
                    self.queue.set_tracks(self.search_results.clone());
                    self.save_settings();
                    self.play_index(0);
                }
            });
        });
        ui.add_space(6.0);

        if self.search_results.is_empty() {
            ui.label(theme::small(tr(
                lang,
                "No results yet. Type a song or artist above.",
                "Chưa có kết quả. Nhập tên bài hát hoặc nghệ sĩ ở trên.",
            )));
            return;
        }

        let mut to_play = None;
        let mut to_save = None;
        egui::ScrollArea::vertical()
            .id_salt("search-results")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, track) in self.search_results.iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 64.0),
                        egui::Sense::click(),
                    );
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    theme::paint_row(ui, rect, response.hovered(), false);

                    let subtitle = format!("{} • {}", track.artist, track.duration_label());
                    theme::track_row(ui, rect, track, &subtitle, 48.0);

                    let loading = self
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.id == track.id);
                    let action_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.max.x - 16.0, rect.center().y),
                        egui::Vec2::splat(24.0),
                    );
                    if loading {
                        ui.put(action_rect, egui::Spinner::new().size(16.0));
                    } else if response.clicked() {
                        to_play = Some(index);
                    }

                    response.context_menu(|ui| {
                        if ui.button(tr(lang, "Play now", "Phát ngay")).clicked() {
                            to_play = Some(index);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Save mp3", "Tải mp3")).clicked() {
                            to_save = Some(index);
                            ui.close();
                        }
                    });
                }
            });

        if let Some(index) = to_save
            && let Some(track) = self.search_results.get(index).cloned()
        {
            self.save_track(&track);
        }
        if let Some(index) = to_play {
            let track = self.search_results[index].clone();
            self.play_track(track);
        }
    }

    fn save_track(&mut self, track: &Track) {
        let dir = self
            .settings
            .download_dir
            .clone()
            .unwrap_or_else(default_download_dir);
        self.downloading = Some(track.id.clone());
        self.status = format!(
            "{} {}…",
            tr(self.settings.language, "Downloading", "Đang tải"),
            track.title
        );
        self.worker.send(Command::DownloadTo {
            track: track.clone(),
            dir,
        });
    }

    /// Player page: the music video (or large artwork).
    fn theatre_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        let Some(track) = self.now_playing.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(theme::small(tr(
                    lang,
                    "Nothing playing yet — pick a song first.",
                    "Chưa phát bài nào — chọn một bài trước.",
                )));
            });
            return;
        };

        let mut video = self.settings.video_enabled;
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - 150.0).max(0.0) / 2.0);
            for (value, label) in [(false, tr(lang, "SONG", "BÀI HÁT")), (true, "VIDEO")] {
                if theme::tab(ui, label, video == value).clicked() {
                    video = value;
                }
            }
        });
        if video != self.settings.video_enabled {
            self.set_video_enabled(video);
        }
        ui.add_space(8.0);

        let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let ratio = VIDEO_WIDTH as f32 / VIDEO_HEIGHT as f32;
        let width = area.width().min(area.height() * ratio);
        let media = egui::Rect::from_center_size(area.center(), egui::vec2(width, width / ratio));

        if let Some(texture) = &self.video_texture {
            ui.painter().image(
                texture.id(),
                media,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            let art = egui::Rect::from_center_size(
                area.center(),
                egui::Vec2::splat(area.width().min(area.height() - 32.0).min(480.0)),
            );
            theme::paint_artwork(ui, art, &track);
            if self.settings.video_enabled && self.video_url.is_some() {
                ui.painter().text(
                    egui::pos2(area.center().x, art.max.y + 18.0),
                    egui::Align2::CENTER_CENTER,
                    tr(lang, "Loading video…", "Đang tải video…"),
                    egui::FontId::proportional(12.0),
                    theme::MUTED,
                );
            }
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.language;
        let now = self.now_playing.clone();
        let duration = now.as_ref().and_then(|track| track.duration);

        // Seek line across the top of the bar.
        let mut current = self.seek_seconds;
        let seek = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = ui.available_width();
                ui.spacing_mut().slider_rail_height = 3.0;
                ui.spacing_mut().interact_size.y = 14.0;
                ui.add_enabled(
                    duration.is_some(),
                    egui::Slider::new(&mut current, 0.0..=duration.unwrap_or(1) as f32)
                        .show_value(false),
                )
            })
            .inner;
        if seek.changed() {
            self.seek_seconds = current;
            self.seek(Duration::from_secs_f32(current));
        }

        // "Not paused" is not "playing": nothing may be loaded, or it has ended.
        let playing = self.player.as_ref().is_some_and(|player| {
            player.has_track() && !player.is_finished() && !player.is_paused()
        });
        let loading = self.pending.is_some();

        // Controls on the left, track in the middle, modes and volume right.
        const LEFT_WIDTH: f32 = 230.0;
        let (row, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), egui::Sense::hover());
        // Reserve space for artwork, a truncated title and the download button.
        let compact = row.width() < 760.0;
        let mut left = row;
        left.set_width(LEFT_WIDTH);
        let mut right = row;
        right.min.x = row.max.x - if compact { 276.0 } else { 330.0 };
        let mut middle = row;
        middle.min.x = left.max.x + 8.0;
        middle.max.x = (right.min.x - 8.0).max(middle.min.x);

        let row_layout = egui::Layout::left_to_right(egui::Align::Center);
        let area = |rect, layout| egui::UiBuilder::new().max_rect(rect).layout(layout);

        ui.scope_builder(area(left, row_layout), |ui| {
            if theme::icon_button(
                ui,
                "⏮",
                false,
                tr(lang, "Previous (Ctrl+←)", "Bài trước (Ctrl+←)"),
            )
            .clicked()
            {
                self.advance_prev();
            }
            let tip = if playing {
                tr(lang, "Pause (Space)", "Tạm dừng (Space)")
            } else {
                tr(lang, "Play (Space)", "Phát (Space)")
            };
            if theme::primary_icon_button(ui, playing, 40.0, tip).clicked() {
                self.toggle_pause();
            }
            if theme::icon_button(
                ui,
                "⏭",
                false,
                tr(lang, "Next (Ctrl+→)", "Bài sau (Ctrl+→)"),
            )
            .clicked()
            {
                self.advance_next();
            }
            if let Some(duration) = duration {
                ui.label(theme::small(format!(
                    "{} / {}",
                    format_duration(self.seek_seconds as u64),
                    format_duration(duration)
                )));
            }
        });

        ui.scope_builder(area(middle, row_layout), |ui| {
            ui.set_clip_rect(middle.intersect(ui.clip_rect()));
            let Some(track) = &now else {
                ui.label(theme::small(tr(
                    lang,
                    "Nothing playing",
                    "Chưa phát bài nào",
                )));
                return;
            };
            let (art, open_art) =
                ui.allocate_exact_size(egui::Vec2::splat(44.0), egui::Sense::click());
            theme::paint_artwork(ui, art, track);
            let mut open = open_art.clicked();
            let text_width = (ui.available_width() - 44.0).max(40.0);
            ui.allocate_ui_with_layout(
                egui::vec2(text_width.min(320.0), 44.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    for text in [
                        egui::RichText::new(&track.title).size(14.0).strong(),
                        egui::RichText::new(&track.artist)
                            .size(12.0)
                            .color(theme::MUTED),
                    ] {
                        let label = egui::Label::new(text)
                            .truncate()
                            .sense(egui::Sense::click());
                        open |= ui.add(label).clicked();
                    }
                },
            );
            if open {
                self.switch_view(View::NowPlaying);
            }
            if self.downloading.as_deref() == Some(track.id.as_str()) {
                ui.spinner();
            } else if theme::icon_button(ui, "⬇", false, tr(lang, "Save mp3", "Tải mp3")).clicked()
            {
                self.save_track(track);
            }
        });

        ui.scope_builder(
            area(right, egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if theme::icon_button(
                    ui,
                    "🔀",
                    self.settings.shuffle,
                    tr(lang, "Shuffle upcoming (S)", "Trộn bài sắp phát (S)"),
                )
                .clicked()
                {
                    self.toggle_shuffle();
                }
                let repeat = self.queue.repeat();
                let (glyph, tip) = match repeat {
                    RepeatMode::Off => ("🔁", tr(lang, "Repeat off (R)", "Không lặp (R)")),
                    RepeatMode::All => ("🔁", tr(lang, "Repeat all (R)", "Lặp tất cả (R)")),
                    RepeatMode::One => ("🔂", tr(lang, "Repeat one (R)", "Lặp một bài (R)")),
                };
                if theme::icon_button(ui, glyph, repeat != RepeatMode::Off, tip).clicked() {
                    self.cycle_repeat();
                }
                if theme::icon_button(ui, "⏹", false, tr(lang, "Stop", "Dừng")).clicked() {
                    self.stop();
                }
                let sleep_label = match self.sleep_deadline {
                    Some(deadline) => {
                        let left = deadline.saturating_duration_since(Instant::now());
                        format!("🌙 {}p", left.as_secs() / 60 + 1)
                    }
                    None => "🌙".to_owned(),
                };
                egui::ComboBox::from_id_salt("sleep-timer")
                    .selected_text(egui::RichText::new(sleep_label).size(12.0))
                    .width(48.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.sleep_deadline.is_none(),
                                tr(lang, "Sleep off", "Tắt hẹn giờ"),
                            )
                            .clicked()
                        {
                            self.sleep_deadline = None;
                        }
                        for minutes in [15, 30, 60, 90] {
                            if ui
                                .selectable_label(
                                    false,
                                    format!(
                                        "{} {minutes} {}",
                                        tr(lang, "Sleep in", "Hẹn giờ sau"),
                                        tr(lang, "min", "phút")
                                    ),
                                )
                                .clicked()
                            {
                                self.sleep_deadline =
                                    Some(Instant::now() + Duration::from_secs(minutes * 60));
                                self.status = format!(
                                    "{} {minutes} {}",
                                    tr(lang, "Sleep timer set to", "Đã hẹn giờ"),
                                    tr(lang, "min", "phút")
                                );
                            }
                        }
                    });
                let mut volume = self.settings.volume;
                ui.spacing_mut().slider_width = if compact { 56.0 } else { 90.0 };
                if ui
                    .add(egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false))
                    .changed()
                {
                    self.set_volume(volume);
                }
                if theme::icon_button(
                    ui,
                    if self.muted { "🔇" } else { "🔊" },
                    self.muted,
                    tr(lang, "Mute (M)", "Tắt tiếng (M)"),
                )
                .clicked()
                {
                    self.toggle_mute();
                }
            },
        );

        let (status, color) = match &self.player_error {
            Some(error) => (
                format!(
                    "{}: {error}",
                    tr(
                        lang,
                        "No audio output available",
                        "Không có thiết bị âm thanh"
                    )
                ),
                theme::DANGER,
            ),
            None => (self.status.clone(), theme::DIM),
        };
        ui.horizontal(|ui| {
            if loading {
                ui.spinner();
            }
            ui.label(egui::RichText::new(status).size(11.0).color(color));
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let lang = self.settings.language;
        let mut open = true;
        let mut eq_changed = false;
        let mut eq_apply = false;
        let mut speed_changed = false;
        let mut speed_apply = false;
        let mut decoder_changed = false;
        let mut lyrics_toggled_on = false;
        let mut sponsorblock_toggled_on = false;
        let mut language_changed = false;
        let mut history_changed = false;
        let mut check_now = false;
        let mut updates_toggled = false;

        egui::Window::new(format!(
            "{} · Oxitune {}",
            tr(lang, "Settings", "Cài đặt"),
            env!("CARGO_PKG_VERSION")
        ))
        .open(&mut open)
        .resizable(true)
        .vscroll(true)
        .default_width(380.0)
        .show(ctx, |ui| {
            let mut language = self.settings.language;
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Language", "Ngôn ngữ"));
                egui::ComboBox::from_id_salt("language")
                    .selected_text(match language {
                        Lang::En => "English",
                        Lang::Vi => "Tiếng Việt",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut language, Lang::En, "English");
                        ui.selectable_value(&mut language, Lang::Vi, "Tiếng Việt");
                    });
            });
            if language != self.settings.language {
                self.settings.language = language;
                language_changed = true;
            }
            ui.separator();
            ui.checkbox(
                &mut self.settings.eq_enabled,
                tr(lang, "Equalizer", "Bộ chỉnh âm"),
            );
            if self.settings.eq_enabled {
                let mut preset: Option<&str> = None;
                egui::ComboBox::from_id_salt("eq-preset")
                    .selected_text(tr(lang, "Preset…", "Mẫu…"))
                    .show_ui(ui, |ui| {
                        for (name, gains) in EQ_PRESETS {
                            if ui
                                .selectable_label(*gains == self.settings.eq_gains, *name)
                                .clicked()
                            {
                                preset = Some(name);
                            }
                        }
                    });
                if let Some(name) = preset
                    && let Some((_, gains)) = EQ_PRESETS.iter().find(|(n, _)| *n == name)
                {
                    self.settings.eq_gains = *gains;
                    eq_changed = true;
                    eq_apply = true;
                }
                for (band, frequency) in EQ_FREQUENCIES.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(format!("{:>5} Hz", *frequency as u32));
                        let response = ui.add(
                            egui::Slider::new(&mut self.settings.eq_gains[band], -12.0..=12.0)
                                .suffix(" dB"),
                        );
                        if response.changed() {
                            eq_changed = true;
                        }
                        // Restarting the decoder per frame makes the audio
                        // stutter, so apply on release (or on click).
                        if response.drag_stopped() || (response.changed() && !response.dragged()) {
                            eq_apply = true;
                        }
                    });
                }
                if ui.button(tr(lang, "Reset EQ", "Đặt lại EQ")).clicked() {
                    self.settings.eq_gains = [0.0; EQ_BANDS];
                    eq_changed = true;
                    eq_apply = true;
                }
            }

            ui.separator();
            let speed_response = ui.add(
                egui::Slider::new(&mut self.settings.playback_speed, 0.5..=2.0).text(tr(
                    lang,
                    "Playback speed",
                    "Tốc độ phát",
                )),
            );
            if speed_response.changed() {
                speed_changed = true;
            }
            if speed_response.drag_stopped()
                || (speed_response.changed() && !speed_response.dragged())
            {
                speed_apply = true;
            }

            ui.separator();
            decoder_changed = ui
                .checkbox(
                    &mut self.settings.video_hwaccel,
                    tr(
                        lang,
                        "Hardware video decoding (auto)",
                        "Giải mã video bằng phần cứng (tự động)",
                    ),
                )
                .changed();
            if ui
                .checkbox(
                    &mut self.settings.lyrics_enabled,
                    tr(lang, "Fetch lyrics", "Tải lời bài hát"),
                )
                .changed()
                && self.settings.lyrics_enabled
            {
                lyrics_toggled_on = true;
            }
            if ui
                .checkbox(
                    &mut self.settings.sponsorblock_enabled,
                    tr(lang, "SponsorBlock auto-skip", "Tự bỏ qua SponsorBlock"),
                )
                .changed()
                && self.settings.sponsorblock_enabled
            {
                sponsorblock_toggled_on = true;
            }
            ui.checkbox(
                &mut self.settings.autoplay,
                tr(lang, "Autoplay similar songs", "Tự phát bài tương tự"),
            );

            ui.separator();
            if ui
                .checkbox(
                    &mut self.settings.history_enabled,
                    tr(
                        lang,
                        "Remember listening history to personalise",
                        "Ghi lịch sử nghe để cá nhân hóa",
                    ),
                )
                .changed()
            {
                history_changed = true;
            }
            if ui
                .add_enabled(
                    !self.habits.is_empty(),
                    egui::Button::new(tr(lang, "Clear history", "Xoá lịch sử")),
                )
                .clicked()
            {
                self.habits.clear();
                history_changed = true;
            }

            ui.separator();
            updates_toggled = ui
                .checkbox(
                    &mut self.settings.check_updates,
                    tr(
                        lang,
                        "Show optional updates",
                        "Thông báo bản cập nhật tùy chọn",
                    ),
                )
                .changed();
            ui.horizontal(|ui| {
                ui.label(concat!("Oxitune ", env!("CARGO_PKG_VERSION")));
                if ui.button(tr(lang, "Check now", "Kiểm tra ngay")).clicked() {
                    check_now = true;
                }
            });

            updates_toggled |= ui
                .checkbox(
                    &mut self.settings.update_yt_dlp,
                    tr(lang, "Keep yt-dlp up to date", "Tự cập nhật yt-dlp"),
                )
                .changed();
            ui.label(theme::small(format!(
                "yt-dlp {}",
                self.yt_dlp_version.as_deref().unwrap_or("—")
            )));

            ui.separator();
            ui.label(tr(lang, "Download folder", "Thư mục tải về"));
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.download_dir_text)
                        .desired_width(280.0)
                        .hint_text(tr(lang, "Empty = music folder", "Để trống = thư mục nhạc")),
                );
                if response.changed() {
                    let text = self.download_dir_text.trim();
                    self.settings.download_dir = (!text.is_empty()).then(|| text.into());
                }
                if response.lost_focus() {
                    self.save_settings();
                }
            });
        });

        self.show_settings = open;
        if decoder_changed {
            self.save_settings();
            if self.video.is_some() {
                let position = self
                    .player
                    .as_ref()
                    .and_then(Player::position)
                    .unwrap_or_default();
                self.start_video(position);
            }
        }
        if eq_changed {
            self.save_settings();
        }
        if eq_apply {
            self.apply_eq();
        }
        if speed_changed {
            self.save_settings();
        }
        if speed_apply {
            self.apply_speed();
        }
        if lyrics_toggled_on && let Some(track) = self.now_playing.clone() {
            self.lyrics_loading = true;
            self.worker.send(Command::FetchLyrics(track));
        }
        if sponsorblock_toggled_on && let Some(track) = self.now_playing.clone() {
            self.worker.send(Command::FetchSkipSegments(track));
        }
        if language_changed {
            self.save_settings();
            #[cfg(windows)]
            self.create_tray(ctx);
        }
        if history_changed {
            self.save_settings();
            // Turned off: the listen in progress is not kept either.
            if !self.settings.history_enabled {
                self.habits.discard();
            }
        }
        if check_now {
            self.check_updates(true);
            self.check_tools();
        }
        if updates_toggled {
            self.save_settings();
        }
        if history_changed || language_changed {
            self.refresh_personal(false);
        }
    }

    fn update_window_title(&mut self, ctx: &egui::Context) {
        let title = match &self.now_playing {
            Some(track) => format!("{} — {} · Oxitune", track.title, track.artist),
            None => "Oxitune".to_owned(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    fn sync_position(&mut self) {
        if self.pending.is_some() {
            self.seek_seconds = self.pending_seek.unwrap_or_default().as_secs_f32();
            return;
        }
        if let Some(player) = &self.player
            && let Some(position) = player.position()
        {
            self.seek_seconds = position.as_secs_f32();
        }
    }

    /// Turn the newest decoded video frame into an egui texture.
    fn poll_video(&mut self, ctx: &egui::Context) {
        let Some(stream) = &self.video else {
            return;
        };
        let Some(image) = stream.latest() else {
            return;
        };
        match &mut self.video_texture {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.video_texture =
                    Some(ctx.load_texture("video", image, egui::TextureOptions::LINEAR));
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events(ctx);
        // The app can sit in the tray for days.
        if self.update_checked_at.elapsed() > Duration::from_secs(24 * 3600) {
            self.check_updates(false);
        }
        if self.required_version.is_some() {
            self.required_update_ui(ctx);
            return;
        }
        self.handle_desktop(ctx);
        // Coming back to the window is likely coming back from installing one.
        let returned = !self.missing_tools.is_empty()
            && ctx.input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::WindowFocused(true)))
            });
        if returned || self.tools_checked_at.elapsed() > Duration::from_secs(24 * 3600) {
            self.check_tools();
        }
        self.handle_mpris();
        let audible = self.player.as_ref().is_some_and(|player| {
            player.has_track() && !player.is_finished() && !player.is_paused()
        });
        self.habits.tick(if audible {
            f64::from(self.settings.playback_speed)
        } else {
            0.0
        });
        self.auto_advance();
        self.sponsorblock_tick();
        self.sleep_tick();
        self.shortcuts(ctx);
        self.sync_position();
        self.poll_video(ctx);

        if self.background {
            self.update_window_title(ctx);
            self.update_mpris();
            self.flush_settings(false);
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        self.remember_window(ctx);
        let bar = |fill, x, y| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(x, y))
        };
        egui::TopBottomPanel::top("search-bar")
            .exact_height(64.0)
            .frame(bar(theme::BG, 16, 8))
            .show(ctx, |ui| self.search_bar(ui));
        if !self.missing_tools.is_empty() {
            egui::TopBottomPanel::top("missing-tools")
                .frame(bar(theme::PANEL, 16, 8))
                .show(ctx, |ui| self.missing_tools_ui(ui));
        }
        egui::TopBottomPanel::bottom("transport")
            .frame(bar(theme::PANEL, 16, 4))
            .show(ctx, |ui| self.transport(ui));
        egui::SidePanel::left("nav")
            .exact_width(SIDEBAR_WIDTH)
            .frame(bar(theme::BG, 8, 8))
            .show(ctx, |ui| self.sidebar(ui));
        let compact = self.view == View::NowPlaying && ctx.available_rect().width() < 640.0;
        if self.view == View::NowPlaying {
            egui::SidePanel::right("player-side")
                .exact_width(if compact { 240.0 } else { 320.0 })
                .frame(bar(theme::BG, 12, 12))
                .show(ctx, |ui| self.player_side_ui(ui));
        }
        egui::CentralPanel::default()
            .frame(bar(theme::BG, if compact { 8 } else { 32 }, 12))
            .show(ctx, |ui| match self.view {
                View::Home => self.home_ui(ui),
                View::Search => self.results_panel(ui),
                View::NowPlaying => self.theatre_ui(ui),
            });
        self.settings_window(ctx);

        self.update_window_title(ctx);
        self.update_mpris();
        self.flush_settings(false);
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.habits.finish();
        self.save_settings();
        self.flush_settings(true);
        self.save_library();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_colors_survive_later_frames_while_still_on_screen() {
        let mut convert = video_converter();
        let mut rgb = vec![0; VIDEO_WIDTH as usize * VIDEO_HEIGHT as usize * 3];
        rgb[..3].copy_from_slice(&[255, 0, 0]);
        let first = convert(&rgb);
        rgb[..3].copy_from_slice(&[0, 255, 0]);
        assert_eq!(convert(&rgb).pixels[0], egui::Color32::GREEN);
        rgb[..3].copy_from_slice(&[0, 0, 255]);
        assert_eq!(convert(&rgb).pixels[0], egui::Color32::BLUE);
        assert_eq!(first.pixels[0], egui::Color32::RED);
    }

    #[test]
    fn upcoming_falls_back_to_the_radio() {
        let mut queue = Queue::new();
        let index = queue.enqueue(Track::new("a", "A", "x"));
        queue.play_at(index).unwrap();
        let related = [Track::new("a", "A", "x"), Track::new("b", "B", "x")];

        assert_eq!(upcoming(&queue, &related, true).unwrap().id, "b");
        queue.set_repeat(RepeatMode::All);
        assert_eq!(upcoming(&queue, &related, true).unwrap().id, "b");
        queue.set_repeat(RepeatMode::Off);
        assert!(upcoming(&queue, &related, false).is_none());
        queue.enqueue(Track::new("c", "C", "x"));
        assert_eq!(upcoming(&queue, &related, true).unwrap().id, "c");
    }
}
