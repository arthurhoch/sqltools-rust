mod legacy;
pub mod oracle;
pub mod script;
pub mod workspace;

mod ui;

pub fn run() -> eframe::Result {
    let paths = std::env::args_os().skip(1).map(Into::into).collect();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1060.0, 720.0])
        .with_min_inner_size([740.0, 470.0]);
    if let Some(icon) = ui::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "SQLTools",
        options,
        Box::new(|context| Ok(Box::new(ui::App::new(context, paths)))),
    )
}
