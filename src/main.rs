#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod attachments;
mod branding;
mod config;
mod dates;
mod html_mail;
mod mail;
mod notifications;
mod platform;
mod quota;
mod sent_store;
mod startup;
mod ui;
mod updater;
mod worker;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--apply-update") {
        return updater::run_helper(&args[2..]);
    }
    if args.get(1).is_some_and(|a| a == "--version") {
        println!("{}", updater::VERSION);
        return Ok(());
    }
    if args.get(1).is_some_and(|a| a == "--check-updates") {
        match updater::check()? {
            Some(update) => println!("Available: {}", update.version),
            None => println!("Current: {}", updater::VERSION),
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--install-shortcut") {
        return platform::install_shortcut();
    }
    if std::env::args().any(|arg| arg == "--enable-startup") {
        return startup::set_enabled(true);
    }
    if std::env::args().any(|arg| arg == "--disable-startup") {
        return startup::set_enabled(false);
    }
    let background = std::env::args().any(|arg| arg == "--background");
    let preview = std::env::args().any(|arg| arg.starts_with("--preview"));
    let Some(_instance) = platform::Instance::acquire(!background, preview)? else {
        return Ok(());
    };
    platform::initialize(preview);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(if preview { "RgMail Preview" } else { "RgMail" })
            .with_active(!background)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([780.0, 540.0])
            .with_icon(platform::app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "RgMail",
        options,
        Box::new(|cc| Ok(Box::new(app::MailApp::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("Không thể mở giao diện: {e}"))
}
