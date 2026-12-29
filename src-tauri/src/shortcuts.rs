use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::rest;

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
    rest::open(
        app,
        rest::Wish {
            route: None,
            command: true,
        },
    );
}
