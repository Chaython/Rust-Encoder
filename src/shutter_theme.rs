//! Shutter Encoder 20.6 visual theme.
//! Palette and egui `Visuals` configuration derived from `VISUAL_PARITY_SPEC.md`
//! (Shutter's `Utils.java` / FlatLaf `FlatDarkLaf`). Applied in dark mode only;
//! the light theme is left as egui's default so existing behaviour is unchanged.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

// ---------------------------------------------------------------------------
// Palette (exact Shutter colors)
// ---------------------------------------------------------------------------

/// Background #202125 — main window / top panel bg
pub const BACKGROUND: Color32 = Color32::from_rgb(32, 33, 37);

/// Panel c30 #1E2023 — main panel backgrounds
pub const C30: Color32 = Color32::from_rgb(30, 32, 35);

/// Collapsible body c25 #191B1E
pub const C25: Color32 = Color32::from_rgb(25, 27, 30);

/// File list c35 #232528
pub const C35: Color32 = Color32::from_rgb(35, 37, 40);

/// Button/combo/field bg c42 #2A2C2F
pub const C42: Color32 = Color32::from_rgb(42, 44, 47);

/// Border c50 #323437
pub const C50: Color32 = Color32::from_rgb(50, 52, 55);

/// Lighter ramp c60 #3C3E41 — widget hover
pub const C60: Color32 = Color32::from_rgb(60, 62, 65);

/// Mid-gray c120 #787878
pub const C120: Color32 = Color32::from_rgb(120, 120, 120);

/// Light text c225 #E1E1E1
pub const C225: Color32 = Color32::from_rgb(225, 225, 225);

/// Near-white section title #EBEBF0
pub const EBEBF0: Color32 = Color32::from_rgb(235, 235, 240);

/// Accent themeColor #669ECC
pub const THEME_COLOR: Color32 = Color32::from_rgb(102, 158, 204);

/// Darken #346C9A
pub const DARKEN: Color32 = Color32::from_rgb(52, 108, 154);

/// Highlight #81C6FD
pub const HIGHLIGHT: Color32 = Color32::from_rgb(129, 198, 253);

/// Error red #E64B3C
pub const RED: Color32 = Color32::from_rgb(230, 75, 60);

/// Status/top bar #232328
pub const STATUS_BAR: Color32 = Color32::from_rgb(35, 35, 40);

/// Window border #2D2D2D
pub const WINDOW_BORDER: Color32 = Color32::from_rgb(45, 45, 45);

/// Pill corner radius used for primary action buttons.
pub const PILL_RADIUS: f32 = 99.0;

/// Field/combo corner radius (FlatLaf TextField.arc = 15).
pub const FIELD_RADIUS: f32 = 15.0;

/// Collapsible section body corner radius (CollapsiblePanel ~12).
pub const PANEL_RADIUS: f32 = 12.0;

// ---------------------------------------------------------------------------
// Theme application
// ---------------------------------------------------------------------------

/// Apply the Shutter theme to `ctx`.
///
/// When `dark` is true the FlatDarkLaf-inspired Shutter palette is configured.
/// When `false` the default egui light theme is restored (existing behaviour).
pub fn apply(ctx: &egui::Context, dark: bool) {
    if dark {
        let mut visuals = Visuals::dark();

        // Window / panel fill = background.
        visuals.window_fill = BACKGROUND;
        visuals.panel_fill = BACKGROUND;

        // Text field / combo background and scrollbar track.
        visuals.text_edit_bg_color = Some(C42);
        visuals.extreme_bg_color = C30;

        // Window / popup border.
        visuals.window_stroke = Stroke::new(1.0, WINDOW_BORDER);

        // Selection: themeColor fill, white text.
        visuals.selection.bg_fill = THEME_COLOR;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);

        // Widgets: FlatDarkLaf-style rounded controls.
        let w = &mut visuals.widgets;

        w.noninteractive.bg_fill = BACKGROUND;
        w.noninteractive.weak_bg_fill = BACKGROUND;
        w.noninteractive.bg_stroke = Stroke::new(1.0, C50);
        w.noninteractive.fg_stroke = Stroke::new(1.0, C225);
        w.noninteractive.corner_radius = CornerRadius::same(FIELD_RADIUS as u8);
        w.noninteractive.expansion = 0.0;

        w.inactive.bg_fill = C42;      // button / field / scrollbar thumb
        w.inactive.weak_bg_fill = C25; // collapsible header band
        w.inactive.bg_stroke = Stroke::new(1.0, C50);
        w.inactive.fg_stroke = Stroke::new(1.0, C225);
        w.inactive.corner_radius = CornerRadius::same(FIELD_RADIUS as u8);
        w.inactive.expansion = 0.0;

        w.hovered.bg_fill = C60;
        w.hovered.weak_bg_fill = C60;
        w.hovered.bg_stroke = Stroke::new(1.0, THEME_COLOR);
        w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.hovered.corner_radius = CornerRadius::same(FIELD_RADIUS as u8);
        w.hovered.expansion = 0.0;

        w.active.bg_fill = THEME_COLOR;
        w.active.weak_bg_fill = THEME_COLOR;
        w.active.bg_stroke = Stroke::new(1.0, DARKEN);
        w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.active.corner_radius = CornerRadius::same(FIELD_RADIUS as u8);
        w.active.expansion = 0.0;

        w.open.bg_fill = C42;
        w.open.weak_bg_fill = C25;
        w.open.bg_stroke = Stroke::new(1.0, C50);
        w.open.fg_stroke = Stroke::new(1.0, C225);
        w.open.corner_radius = CornerRadius::same(FIELD_RADIUS as u8);
        w.open.expansion = 0.0;

        ctx.set_visuals(visuals);
    } else {
        ctx.set_visuals(Visuals::light());
    }
}

/// Paint a Shutter-styled collapsible section body: `c25` fill with a `c42`
/// border and `PANEL_RADIUS` corner radius. Intended to wrap the contents of
/// each `CollapsingHeader` in `options_ui`.
pub fn section_body(ui: &mut egui::Ui, add_body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(C25)
        .stroke(Stroke::new(1.0, C42))
        .inner_margin(egui::Margin::same(10))
        .corner_radius(CornerRadius::same(PANEL_RADIUS as u8))
        .show(ui, add_body);
}

// ---------------------------------------------------------------------------
// Left-column workflow helpers (Shutter ChooseFiles / ChooseFunction /
// Destination / Progress panels)
// ---------------------------------------------------------------------------

/// Shutter-style pill action button (btnBrowse / btnStart / btnCancel use the
/// Montserrat bold font on the c42 button with `Button.arc = 99`). Colors come
/// from the applied theme (inactive c42 + c50 hairline, hover c60 + accent
/// stroke, active themeColor); this only adds Shutter's pill shape.
pub fn pill_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let button = egui::Button::new(text).corner_radius(PILL_RADIUS as u8);
    ui.add_enabled(enabled, button)
}

/// Frame for a left-column workflow panel: c30 fill, c42 hairline border and
/// PANEL_RADIUS corners — the CollapsiblePanel look with displayIcon=false.
pub fn left_panel_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(C30)
        .stroke(Stroke::new(1.0, C42))
        .corner_radius(CornerRadius::same(PANEL_RADIUS as u8))
        .inner_margin(egui::Margin::same(8))
}

/// Near-white bold panel title, like CollapsiblePanel's section titles.
pub fn panel_title(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).color(EBEBF0).strong().size(14.0));
}

/// Shutter-style fully rounded progress bar (Progress.java `progressBar`:
/// c42 track, themeColor fill, c50 1 px border, arc 99) with an optional
/// centered readout such as "0%".
pub fn progress_bar(ui: &mut egui::Ui, fraction: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 14.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    painter.rect_filled(rect, radius, C42);
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let width = (rect.width() * fraction).max(radius * 2.0).min(rect.width());
        let fill_rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height()));
        painter.rect_filled(fill_rect, radius, THEME_COLOR);
    }
    painter.rect_stroke(rect, radius, Stroke::new(1.0, C50), egui::StrokeKind::Inside);
    if !text.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(10.0),
            C225,
        );
    }
}
