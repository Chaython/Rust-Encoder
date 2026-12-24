//! Shutter Encoder 20.6 visual theme.
//! Palette and egui `Visuals` configuration derived from `VISUAL_PARITY_SPEC.md`
//! (Shutter's `Utils.java` / FlatLaf `FlatDarkLaf`). Applied in dark mode only;
//! the light theme is left as egui's default so existing behaviour is unchanged.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

// ---------------------------------------------------------------------------
// Shutter typography (Magneto / FreeSans / Montserrat)
// ---------------------------------------------------------------------------

/// Shutter's bundled fonts, copied verbatim from the reference
/// `shutter-encoder-20.6/fonts/` directory into `assets/fonts/` so they can be
/// embedded into the binary. Shutter itself only references them by logical
/// family name; embedding the real files gives the Rust app the same faces.
///
/// - Magneto      -> the window title (Shutter: 'Magneto PLAIN 17', TopBar.java)
/// - FreeSans     -> the main UI text (Shutter's mainFont)
/// - Montserrat   -> button labels (Shutter's boldFont; the bundled file is the
///   Regular weight, which matches Shutter's own PLAIN-style button text)
const MAGNETO_TTF: &[u8] = include_bytes!("../assets/fonts/Magneto.ttf");
const FREE_SANS_TTF: &[u8] = include_bytes!("../assets/fonts/FreeSans.ttf");
const MONTSERRAT_TTF: &[u8] = include_bytes!("../assets/fonts/Montserrat.ttf");

/// egui [`egui::FontFamily::Name`] for the Shutter window title (Magneto).
pub const TITLE_FAMILY: &str = "ShutterTitle";

/// egui [`egui::FontFamily::Name`] for Shutter button labels (Montserrat).
pub const BUTTON_FAMILY: &str = "ShutterButton";

/// Install Shutter's fonts into `ctx` and bind them to their roles:
/// FreeSans becomes the primary proportional font (all body text) with the
/// bundled egui fonts kept as per-glyph fallbacks, Magneto backs
/// [`TITLE_FAMILY`] for the header title and Montserrat backs
/// [`BUTTON_FAMILY`] for every widget using [`egui::TextStyle::Button`].
///
/// Idempotent per egui context (tracked in the context data map), so it is
/// safe to call from every frame and from the headless render test.
///
/// set_fonts is deferred (the definitions become active at the start of the
/// *next* pass), so this is a two-pass state machine:
///
/// - first pass: queue the font definitions and return false — the custom
///   families are not bound yet, callers must keep using the default
///   proportional font for this pass;
/// - second pass: the Shutter fonts are active, point the Button text style
///   at Montserrat (also unsafe before the fonts are active) and return
///   true;
/// - later passes: return true without touching anything.
pub fn install_fonts(ctx: &egui::Context) -> bool {
    // 0 = not queued, 1 = queued (active next pass), 2 = active + styled.
    const NOT_QUEUED: u8 = 0;
    const QUEUED: u8 = 1;
    const ACTIVE: u8 = 2;
    let marker = egui::Id::new("rust_encoder.shutter_fonts_installed");
    let state = ctx.data(|data| data.get_temp::<u8>(marker).unwrap_or(NOT_QUEUED));
    if state >= ACTIVE {
        return true;
    }
    if state == QUEUED {
        // The queued definitions were applied when this pass started, so the
        // Shutter families are bound now. Swap the button font only now.
        ctx.all_styles_mut(|style| {
            let size = style
                .text_styles
                .get(&egui::TextStyle::Button)
                .map(|font_id| font_id.size)
                .unwrap_or(14.0);
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(size, egui::FontFamily::Name(BUTTON_FAMILY.into())),
            );
        });
        ctx.data_mut(|data| data.insert_temp(marker, ACTIVE));
        return true;
    }
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "FreeSans".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(FREE_SANS_TTF)),
    );
    fonts.font_data.insert(
        "Magneto".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(MAGNETO_TTF)),
    );
    fonts.font_data.insert(
        "Montserrat".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(MONTSERRAT_TTF)),
    );
    // FreeSans leads the proportional ramp; the bundled fonts stay behind it
    // so glyphs FreeSans lacks (CJK, emoji, …) still render.
    if let Some(proportional) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        proportional.insert(0, "FreeSans".to_owned());
    }
    fonts.families.insert(
        egui::FontFamily::Name(TITLE_FAMILY.into()),
        vec!["Magneto".to_owned()],
    );
    fonts.families.insert(
        egui::FontFamily::Name(BUTTON_FAMILY.into()),
        vec!["Montserrat".to_owned()],
    );
    ctx.set_fonts(fonts);
    // The definitions become active at the start of the next pass; the
    // button font swap happens then (see the QUEUED branch above).
    ctx.data_mut(|data| data.insert_temp(marker, QUEUED));
    false
}

// ---------------------------------------------------------------------------
// Undecorated-window title bar helpers
// ---------------------------------------------------------------------------

/// Shutter title-bar window controls. Shutter's top bar uses flat 15 px SVG
/// icons that brighten on hover; these are the egui equivalents drawn with
/// the painter (font-independent glyphs).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowControl {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Draw one flat window-control glyph in the current layout and return true
/// when it was clicked. The caller maps the result to a viewport command.
pub fn window_control(ui: &mut egui::Ui, kind: WindowControl) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(30.0, 22.0), egui::Sense::click());
    // Shutter brightens its icons on hover (no background fill).
    let color = if response.hovered() { Color32::WHITE } else { C225 };
    let painter = ui.painter();
    let center = rect.center();
    let stroke = Stroke::new(1.4, color);
    match kind {
        WindowControl::Minimize => {
            painter.line_segment(
                [center - egui::vec2(5.0, 0.0), center + egui::vec2(5.0, 0.0)],
                stroke,
            );
        }
        WindowControl::Maximize => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, egui::vec2(9.0, 9.0)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        WindowControl::Restore => {
            // Two offset square outlines: the Windows restore glyph.
            painter.rect_stroke(
                egui::Rect::from_center_size(
                    center + egui::vec2(2.0, -2.0),
                    egui::vec2(8.0, 8.0),
                ),
                0.0,
                Stroke::new(1.2, color),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                egui::Rect::from_center_size(
                    center + egui::vec2(-1.0, 1.0),
                    egui::vec2(8.0, 8.0),
                ),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        WindowControl::Close => {
            let d = 4.5;
            painter.line_segment(
                [center - egui::vec2(d, d), center + egui::vec2(d, d)],
                stroke,
            );
            painter.line_segment(
                [center - egui::vec2(d, -d), center + egui::vec2(d, -d)],
                stroke,
            );
        }
    }
    let tooltip = match kind {
        WindowControl::Minimize => "Minimize",
        WindowControl::Maximize => "Maximize",
        WindowControl::Restore => "Restore",
        WindowControl::Close => "Close",
    };
    // `on_hover_text` consumes the response, so chain the click query onto it.
    response.on_hover_text(tooltip).clicked()
}

/// Turn `rect` into a window drag region for the undecorated title bar:
/// pressing it starts a native window drag (keeping the window movable) and
/// double-clicking toggles maximize/restore, the standard title-bar
/// behaviour. Widgets drawn later on top of other rects keep their clicks;
/// this region must not overlap interactive widgets.
pub fn drag_region(ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id) {
    let response = ui.interact(rect, id, egui::Sense::drag());
    let ctx = ui.ctx();
    // For a drag-only widget `drag_started()` is true from the press frame,
    // which starts the native window drag immediately.
    if response.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let maximized = ctx
            .input(|input| {
                input
                    .raw
                    .viewports
                    .get(&egui::ViewportId::ROOT)
                    .and_then(|info| info.maximized)
            })
            .unwrap_or(false);
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

// ---------------------------------------------------------------------------
// Window corner rounding (Windows 11 DWM)
// ---------------------------------------------------------------------------

/// Ask Windows to round the window corners, matching Shutter's 15 px rounded
/// window shape (Main.java `AntiAliasedRoundRectangle`). eframe does not
/// expose the window handle, so the root window is located by its title and
/// [`DWMWA_WINDOW_CORNER_PREFERENCE`] is set to `DWMWCP_ROUND`.
///
/// Silent no-op when the lookup fails or on Windows 10 (the attribute does
/// not exist there), where the window keeps square corners. Called from the
/// app's first frames; retries a few times in case the window handle is not
/// discoverable yet. Whether the rounding is actually visible on a
/// borderless window depends on the Windows build and needs visual review.
pub fn apply_rounded_corners(window_title: &str) {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicU32, Ordering};

        static ATTEMPTS: AtomicU32 = AtomicU32::new(0);
        const MAX_ATTEMPTS: u32 = 10;
        if ATTEMPTS.fetch_add(1, Ordering::Relaxed) >= MAX_ATTEMPTS {
            return;
        }

        let title: Vec<u16> =
            window_title.encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe { find_window_w(std::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return;
        }

        // DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2.
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_ROUND: i32 = 2;
        let preference = DWMWCP_ROUND;
        let _result = unsafe {
            dwm_set_window_attribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &preference as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            )
        };
        // S_OK (0) on Windows 11; any other HRESULT (Windows 10, unsupported
        // build) is ignored — the window simply keeps square corners.
    }
    #[cfg(not(windows))]
    {
        let _ = window_title;
    }
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "FindWindowW"]
    fn find_window_w(
        class_name: *const u16,
        window_name: *const u16,
    ) -> *mut std::ffi::c_void;
}

#[cfg(windows)]
#[link(name = "dwmapi")]
unsafe extern "system" {
    #[link_name = "DwmSetWindowAttribute"]
    fn dwm_set_window_attribute(
        hwnd: *mut std::ffi::c_void,
        attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

/// Hand a press to Windows' native window resize: the standard trick for
/// borderless windows. Sending WM_NCLBUTTONDOWN with an HT* hit-test code
/// lets DefWindowProc run its modal resize loop — correct cursors, min-size
/// enforcement from WM_GETMINMAXINFO, and (unlike egui's size-only viewport
/// commands) the ability to move the window origin, which is what left and
/// top edge drags need. `ht_code` is an HTTOPLEFT-style constant.
pub fn native_resize_begin(window_title: &str, ht_code: i32) -> bool {
    #[cfg(windows)]
    {
        let title: Vec<u16> =
            window_title.encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe { find_window_w(std::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() { return false; }
        let mut point = POINT { x: 0, y: 0 };
        if unsafe { get_cursor_pos(&mut point as *mut POINT) } == 0 { return false; }
        // WM_NCLBUTTONDOWN = 0x00A1; lParam = MAKELPARAM(screen_x, screen_y).
        let lparam = ((point.y as isize) << 16) | ((point.x as isize) & 0xFFFF);
        unsafe {
            release_capture();
            send_message_w(hwnd, 0x00A1, ht_code as usize, lparam);
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (window_title, ht_code);
        false
    }
}

#[cfg(windows)]
#[repr(C)]
struct POINT { x: i32, y: i32 }

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "ReleaseCapture"]
    fn release_capture() -> i32;
    #[link_name = "SendMessageW"]
    fn send_message_w(
        hwnd: *mut std::ffi::c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
    #[link_name = "GetCursorPos"]
    fn get_cursor_pos(point: *mut POINT) -> i32;
}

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

/// Highlight #81C6FD (FlatLaf `highlightColor` = themeColor + 25): the hover
/// and focus accent. Shutter paints checkbox/slider hover borders and focused
/// borders with it (VISUAL_PARITY_SPEC.md, highlightColor row); wired into the
/// hovered widget stroke in [`apply`] below.
pub const HIGHLIGHT: Color32 = Color32::from_rgb(129, 198, 253);

/// Error red #E64B3C: destructive action fill. Wired into the danger button
/// helpers below ([`danger_button`] / [`danger_small_button`]).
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
        // Spec: the hover/focus accent is highlightColor #81C6FD (checkbox
        // hover border, slider hover, focused border), not the selection blue.
        w.hovered.bg_stroke = Stroke::new(1.0, HIGHLIGHT);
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

/// Shutter-style secondary button: the theme's button colors with the same
/// pill shape as [`pill_button`] (`Button.arc = 99`). For the many small
/// actions scattered through the panels and tool rows.
pub fn secondary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text).corner_radius(PILL_RADIUS as u8))
}

/// Small variant of [`secondary_button`] — `ui.small_button` sizing with the
/// pill shape, for compact rows (job list, EDL controls).
pub fn secondary_small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text).small().corner_radius(PILL_RADIUS as u8))
}

/// Destructive action button (delete / remove / clear): permanent Shutter red
/// `#E64B3C` fill with the pill shape. [`egui::Button::fill`] overrides the
/// hover/active background effects, so the red stays stable in every state.
pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text).fill(RED).corner_radius(PILL_RADIUS as u8))
}

/// Small variant of [`danger_button`].
pub fn danger_small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(text).small().fill(RED).corner_radius(PILL_RADIUS as u8))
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
