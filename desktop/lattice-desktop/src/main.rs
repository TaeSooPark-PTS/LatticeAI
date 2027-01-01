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
    iced::daemon(app::App::start, app::App::update, view::window)
        .title("Lattice AI")
        .theme(|app: &app::App, _| look::theme(app.prefs.shade))
        .subscription(app::App::events)
        .font(look::FONT_FILE)
        .default_font(look::FONT)
        .run()
}
