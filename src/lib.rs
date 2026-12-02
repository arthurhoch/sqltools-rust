mod launcher;
mod legacy;
pub mod oracle;
pub(crate) mod printing;
pub mod script;
pub mod workspace;

mod ui;

pub fn run() -> eframe::Result {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--launcher") {
        let mut forwarded = args.into_iter().skip(1).peekable();
        let config = if forwarded.peek().is_some_and(|arg| arg == "--config") {
            forwarded.next();
            let path = forwarded.next().filter(|arg| arg != "--").ok_or_else(|| {
                eframe::Error::AppCreation(Box::new(std::io::Error::other(
                    "Pass a launcher configuration path after --config.",
                )))
            })?;
            Some(path.into())
        } else {
            None
        };
        if forwarded.peek().is_some_and(|arg| arg == "--") {
            forwarded.next();
        }
        return ui::launcher::run(config, forwarded.collect());
    }
    let paths = args.into_iter().map(Into::into).collect();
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
