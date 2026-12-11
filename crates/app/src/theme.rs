//! Visual identity: colours, fonts and the small painting helpers used by the
//! player UI. Kept separate so the screens stay readable.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Response, RichText, Sense, Stroke, Ui,
    Vec2,
};
use oxitune_core::Track;

pub const BG: Color32 = Color32::from_rgb(3, 3, 3);
pub const PANEL: Color32 = Color32::from_rgb(33, 33, 33);
pub const CARD: Color32 = Color32::from_rgb(33, 33, 33);
pub const CARD_HOVER: Color32 = Color32::from_rgb(48, 48, 48);
pub const SELECTED: Color32 = Color32::from_rgb(58, 58, 58);
/// Oxitune orange: progress bar, active highlights, brand mark.
pub const ACCENT: Color32 = Color32::from_rgb(0xF2, 0x68, 0x2A);
pub const TEXT: Color32 = Color32::from_rgb(255, 255, 255);
pub const MUTED: Color32 = Color32::from_rgb(170, 170, 170);
pub const DIM: Color32 = Color32::from_rgb(113, 113, 113);
pub const DANGER: Color32 = Color32::from_rgb(255, 78, 69);
pub const LINE: Color32 = Color32::from_rgb(48, 48, 48);

/// Fonts (Noto Sans covers Vietnamese; the symbol fonts cover media glyphs and
/// arrows that the default egui fonts miss) plus the dark widget style.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto-sans".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSans-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "noto-symbols".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSansSymbols-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "noto-symbols2".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSansSymbols2-Regular.ttf"
        ))),
    );

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "noto-symbols2".to_owned());
    proportional.insert(0, "noto-symbols".to_owned());
    proportional.insert(0, "noto-sans".to_owned());

    let monospace = fonts.families.entry(FontFamily::Monospace).or_default();
    monospace.push("noto-sans".to_owned());
    monospace.push("noto-symbols".to_owned());
    monospace.push("noto-symbols2".to_owned());

    ctx.set_fonts(fonts);
    // Force the dark theme even when the OS (e.g. Windows in light mode) asks
    // for a light one; the palette below is designed for dark only.
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    // Always reserve a visible scrollbar: floating bars are invisible until the
    // user already scrolls, which reads as "the list cannot scroll".
    style.spacing.scroll.bar_width = 10.0;
    style.spacing.scroll.floating = false;

    let visuals = &mut style.visuals;
    *visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = CARD;
    visuals.faint_bg_color = CARD;
    visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);
    visuals.slider_trailing_fill = true;

    let w = &mut visuals.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::NONE;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, MUTED);
    // `bg_fill` drives slider rails/handles and checkboxes; keep it lighter
    // than both the black page and the #212121 bars so controls stay visible.
    w.inactive.bg_fill = Color32::from_rgb(90, 90, 90);
    w.inactive.weak_bg_fill = CARD;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.hovered.bg_fill = Color32::from_rgb(145, 145, 145);
    w.hovered.weak_bg_fill = CARD_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, LINE);
    w.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.active.bg_fill = TEXT;
    w.active.weak_bg_fill = SELECTED;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.open.bg_fill = CARD_HOVER;
    w.open.weak_bg_fill = CARD_HOVER;

    for widget in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        widget.corner_radius = CornerRadius::same(9);
    }

    ctx.set_style(style);
}

pub fn heading(text: impl Into<String>) -> RichText {
    RichText::new(text).size(24.0).strong()
}

pub fn small(text: impl Into<String>) -> RichText {
    RichText::new(text).size(11.5).color(MUTED)
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(
            RichText::new(title.to_uppercase())
                .size(10.5)
                .strong()
                .color(DIM),
        );
    });
    ui.add_space(1.0);
}

pub fn paint_row(ui: &Ui, rect: egui::Rect, hovered: bool, selected: bool) {
    if selected || hovered {
        let fill = if selected { CARD } else { CARD_HOVER };
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    }
}

/// Artwork followed by a title and a muted second line.
pub fn track_row(ui: &Ui, rect: egui::Rect, track: &Track, subtitle: &str, art_size: f32) {
    let art = egui::Rect::from_min_size(
        egui::pos2(rect.min.x + 8.0, rect.center().y - art_size / 2.0),
        Vec2::splat(art_size),
    );
    paint_artwork(ui, art, track);
    let x = art.max.x + 14.0;
    let width = (rect.max.x - x - 56.0).max(40.0);
    let mid = rect.center().y;
    text_centered(
        ui,
        egui::pos2(x, mid - 10.0),
        &track.title,
        14.0,
        TEXT,
        width,
    );
    text_centered(ui, egui::pos2(x, mid + 11.0), subtitle, 12.5, MUTED, width);
}

/// The mark (a ring around three bars, as in `brand/mark.svg`) and the name.
pub fn brand(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    // Coordinates of the 1024-unit SVG, cropped to the ring.
    let scale = rect.width() / 804.0;
    let at = |x: f32, y: f32| rect.min + egui::vec2(x - 110.0, y - 110.0) * scale;
    let ring = Stroke::new(104.0 * scale, ACCENT);
    ui.painter()
        .circle_stroke(rect.center(), 350.0 * scale, ring);
    for (x, top) in [(342.0, 468.0), (468.0, 350.0), (594.0, 500.0)] {
        let bar = egui::Rect::from_min_max(at(x, top), at(x + 88.0, 812.0));
        ui.painter().rect_filled(bar, 0.0, ACCENT);
    }
    ui.label(RichText::new("Oxitune").size(19.0).strong())
        .on_hover_text(concat!("v", env!("CARGO_PKG_VERSION")));
}

/// Text tab with an underline when selected.
pub fn tab(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let color = if selected { TEXT } else { MUTED };
    let response = ui
        .add(egui::Button::new(RichText::new(label).size(13.0).strong().color(color)).frame(false));
    if selected {
        let y = response.rect.bottom() + 4.0;
        ui.painter()
            .hline(response.rect.x_range(), y, Stroke::new(2.0_f32, TEXT));
    }
    response
}

pub fn paint_artwork(ui: &Ui, rect: egui::Rect, track: &Track) {
    paint_cover(ui, rect, track.thumbnail.as_deref(), &track.title);
}

/// Artwork with a letter placeholder when there is no thumbnail.
pub fn paint_cover(ui: &Ui, rect: egui::Rect, url: Option<&str>, title: &str) {
    // Paint the placeholder first; a thumbnail that fails to load simply
    // leaves it visible instead of egui's error glyph.
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), CARD_HOVER);
    let initial = title
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional(rect.height() * 0.35),
        DIM,
    );
    if let Some(url) = url {
        let mut image =
            egui::Image::from_uri(sized_thumbnail(url, rect.height())).corner_radius(6.0);
        // Centre-crop instead of stretching 16:9 video thumbnails.
        if let Ok(egui::load::TexturePoll::Ready { texture }) =
            image.load_for_size(ui.ctx(), rect.size())
        {
            image = image.uv(cover_uv(texture.size, rect.size()));
        }
        image.paint_at(ui, rect);
    }
}

/// YouTube hands out 720p frames; small tiles use the 320x180 one, which takes a
/// fifth of the memory once decoded.
fn sized_thumbnail(url: &str, height: f32) -> std::borrow::Cow<'_, str> {
    if height <= 64.0 && url.contains("=w544-h544-") {
        return url.replace("=w544-h544-", "=w120-h120-").into();
    }
    let id = url
        .strip_prefix("https://i.ytimg.com/vi/")
        .and_then(|rest| rest.split_once('/'));
    match id {
        Some((id, _)) if height <= 160.0 => {
            format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg").into()
        }
        _ => url.into(),
    }
}

/// UV rectangle that fills `target` with the centre of an image of `source` size.
fn cover_uv(source: Vec2, target: Vec2) -> egui::Rect {
    let ratio = (target.x / target.y) / (source.x / source.y);
    egui::Rect::from_center_size(
        egui::pos2(0.5, 0.5),
        egui::vec2(ratio.min(1.0), (1.0 / ratio).min(1.0)),
    )
}

/// Play triangle `height` tall, its centroid on `center` so it looks centred
/// (font glyphs sit off-centre).
pub fn paint_play(ui: &Ui, center: egui::Pos2, height: f32, color: Color32) {
    let width = height * 0.87;
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            center + egui::vec2(-width / 3.0, -height / 2.0),
            center + egui::vec2(width * 2.0 / 3.0, 0.0),
            center + egui::vec2(-width / 3.0, height / 2.0),
        ],
        color,
        Stroke::NONE,
    ));
}

fn paint_pause(ui: &Ui, center: egui::Pos2, height: f32, color: Color32) {
    let bar = egui::vec2(height * 0.28, height);
    for side in [-1.0, 1.0] {
        let at = center + egui::vec2(side * height * 0.27, 0.0);
        ui.painter()
            .rect_filled(egui::Rect::from_center_size(at, bar), 1.0, color);
    }
}

/// The brand mark scaled to `size` pixels, for the window and tray icons.
pub fn mark_rgba(size: u32) -> Option<Vec<u8>> {
    const MARK: &[u8] = include_bytes!("../../../brand/mark.png");
    let mark = image::load_from_memory(MARK).ok()?.into_rgba8();
    Some(image::imageops::resize(&mark, size, size, image::imageops::Lanczos3).into_raw())
}

/// Paint a single line of text, eliding it with `…` when it does not fit.
pub fn text(ui: &Ui, pos: egui::Pos2, value: &str, size: f32, color: Color32, max_width: f32) {
    let galley = layout_line(ui, value, size, color, max_width);
    ui.painter().galley(pos, galley, color);
}

fn layout_line(
    ui: &Ui,
    value: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        value.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts(|fonts| fonts.layout_job(job))
}

/// Draw single-line text vertically centred on `pos.y` (top-left x).
pub fn text_centered(
    ui: &Ui,
    pos: egui::Pos2,
    value: &str,
    size: f32,
    color: Color32,
    max_width: f32,
) {
    let galley = layout_line(ui, value, size, color, max_width);
    let top = pos.y - galley.size().y / 2.0;
    ui.painter().galley(egui::pos2(pos.x, top), galley, color);
}

pub fn icon_button(ui: &mut Ui, glyph: &str, active: bool, tooltip: &str) -> Response {
    icon_button_sized(ui, glyph, 32.0, active, tooltip)
}

pub fn icon_button_sized(
    ui: &mut Ui,
    glyph: &str,
    size: f32,
    active: bool,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    if active || hovered {
        ui.painter().circle_filled(
            rect.center(),
            size * 0.5,
            if active { SELECTED } else { CARD_HOVER },
        );
    }
    let color = if active || hovered { TEXT } else { MUTED };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(size * 0.5),
        color,
    );
    response.on_hover_text(tooltip)
}

pub fn primary_icon_button(ui: &mut Ui, playing: bool, size: f32, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let fill = if response.hovered() {
        Color32::from_rgb(230, 230, 230)
    } else {
        TEXT
    };
    ui.painter().circle_filled(rect.center(), size * 0.5, fill);
    if playing {
        paint_pause(ui, rect.center(), size * 0.36, BG);
    } else {
        paint_play(ui, rect.center(), size * 0.36, BG);
    }
    // Painted shapes carry no text for screen readers; the tooltip names them.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tooltip));
    response.on_hover_text(tooltip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_tiles_use_the_small_youtube_thumbnail() {
        let large = "https://i.ytimg.com/vi/abc/hq720.jpg?sqp=x";
        assert_eq!(
            sized_thumbnail(large, 48.0),
            "https://i.ytimg.com/vi/abc/mqdefault.jpg"
        );
        assert_eq!(sized_thumbnail(large, 480.0), large);
        let other = "https://lh3.googleusercontent.com/a=w60";
        assert_eq!(sized_thumbnail(other, 48.0), other);
        assert_eq!(
            sized_thumbnail("https://lh3/a=w544-h544-l90", 48.0),
            "https://lh3/a=w120-h120-l90"
        );
    }

    #[test]
    fn cover_uv_crops_the_longer_side() {
        let uv = cover_uv(egui::vec2(160.0, 90.0), Vec2::splat(48.0));
        assert!((uv.width() - 0.5625).abs() < 1e-4 && uv.height() == 1.0);
        let uv = cover_uv(Vec2::splat(100.0), egui::vec2(160.0, 90.0));
        assert!(uv.width() == 1.0 && (uv.height() - 0.5625).abs() < 1e-4);
    }
}
