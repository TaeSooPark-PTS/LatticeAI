//! Lattice AI for Windows, macOS and Linux, drawn with iced on Direct3D 12, Metal or Vulkan.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod icons;
mod ime_guard;
mod look;
mod panel;
mod screens;
mod smoke;
mod tray;
mod view;
mod voice;

fn main() -> iced::Result {
    let app = iced::daemon(app::App::start, app::App::update, view::window)
        .title("Lattice AI")
        .theme(|app: &app::App, _| look::theme(app.prefs.shade))
        .subscription(app::App::events)
        .default_font(look::FONT);
    let fonts = look::FONT_FILES.into_iter();
    fonts.fold(app, |app, font| app.font(font)).run()
}
