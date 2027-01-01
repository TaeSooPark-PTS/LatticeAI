//! Lattice AI for Windows, macOS and Linux, drawn with iced on Direct3D 12, Metal or Vulkan.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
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
        .theme(|_: &app::App, _| look::theme())
        .subscription(app::App::events)
        .font(look::FONT_FILE)
        .default_font(look::FONT)
        .run()
}
