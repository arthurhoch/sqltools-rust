pub mod oracle;
pub mod script;
pub mod workspace;

mod ui;

pub fn run() -> eframe::Result {
    let paths = std::env::args_os().skip(1).map(Into::into).collect();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 790.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "SQLTools",
        options,
        Box::new(|context| Ok(Box::new(ui::App::new(context, paths)))),
    )
}
