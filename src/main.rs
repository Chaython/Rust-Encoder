mod app;
mod shutter_theme;

fn main() -> eframe::Result {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("Rust Encoder {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Rust Encoder")
        // Shutter's window is undecorated: the app draws its own title
        // bar with window controls (header_ui / shutter_theme), so the
        // native OS title bar must not show.
        .with_decorations(false)
        // Open wide enough for the three-pane workspace layout (the
        // narrow single-column layout only kicks in under 1250 px).
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([740.0, 550.0]);
    // Shutter's window/taskbar icon (ref/icon.png): embedded at compile time
    // and decoded to RGBA for egui's IconData; eframe then installs it as the
    // native window icon (WM_SETICON on Windows). Graceful fallback: if the
    // PNG ever fails to decode, the default egui icon stays in place.
    if let Ok(img) = image::load_from_memory_with_format(
        include_bytes!("../ref/icon.png"),
        image::ImageFormat::Png,
    ) {
        let rgba = img.to_rgba8();
        let (width, height) = (rgba.width(), rgba.height());
        viewport = viewport.with_icon(eframe::egui::IconData {
            rgba: rgba.into_raw(),
            width,
            height,
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Rust Encoder",
        options,
        Box::new(|_creation_context| Ok(Box::new(app::EncoderApp::new()))),
    )
}
