use tauri::{AppHandle, Emitter, Manager, Url};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::{backend::DesktopBackend, tray};

const EVENT: &str = "lattice:open-command";

pub(crate) fn install(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    app.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, _, event| {
                if event.state() == ShortcutState::Pressed {
                    open_command(app);
                }
            })
            .build(),
    )?;
    app.global_shortcut().register("CommandOrControl+Shift+L")?;
    Ok(())
}

fn open_command(app: &AppHandle) {
    if let Some(window) = tray::raise(app) {
        let _ = window.emit(EVENT, ());
        let shell = app.state::<std::sync::Arc<DesktopBackend>>();
        if Url::parse(shell.origin())
            .ok()
            .zip(window.url().ok())
            .is_some_and(|(backend, current)| {
                backend.origin() == current.origin() && current.path() == "/app"
            })
        {
            let _ = window.eval("window.dispatchEvent(new Event('lattice:open-command'))");
        }
    }
}
