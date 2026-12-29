mod backend;
mod deeplink;
mod folder;
mod light;
mod rest;
mod shortcuts;
mod topology;
mod tray;

use std::sync::Arc;

use backend::{BackendStatus, DesktopBackend};
use tauri::{Manager, State};

#[tauri::command]
fn backend_origin(state: State<'_, Arc<DesktopBackend>>) -> String {
    state.origin().to_string()
}

#[tauri::command]
async fn backend_status(app: tauri::AppHandle) -> BackendStatus {
    let state = Arc::clone(&app.state::<Arc<DesktopBackend>>());
    state.status().await
}

#[tauri::command]
async fn select_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    folder::select_folder(app).await
}

fn boot(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else {
        tracing::warn!("main webview window not found during boot");
        return;
    };
    if let Err(err) = window.set_title("Lattice AI") {
        tracing::warn!("failed to set window title: {err}");
    }
    if let Err(err) = window.show() {
        tracing::warn!("failed to show window: {err}");
    }
    if let Err(err) = window.set_focus() {
        tracing::warn!("failed to focus window: {err}");
    }

    let shell = Arc::clone(&app.state::<Arc<DesktopBackend>>());
    let handle = app.handle().clone();
    let (door, door_window) = (Arc::downgrade(&shell), window.clone());
    shell.when_waiting(move || {
        if let Some(shell) = door.upgrade() {
            deeplink::navigate(&door_window, &shell, None);
        }
    });
    tauri::async_runtime::spawn(async move {
        if shell.prepare_gateway().await {
            deeplink::ready(&handle, window);
            shell.start_worker().await;
        }
    });
}

fn stop_worker<R: tauri::Runtime, M: Manager<R>>(manager: &M) {
    if let Some(shell) = manager.try_state::<Arc<DesktopBackend>>() {
        let shell = Arc::clone(&shell);
        tauri::async_runtime::block_on(async move {
            shell.stop_gateway().await;
            shell.stop().await;
        });
    }
}

fn main() {
    let home =
        lattice_host::supervisor::worker_env::ltcai_home(&lattice_host::supervisor::SystemProbe);
    let _ = lattice_host::logging::init(lattice_host::logging::log_dir(home.as_deref()).as_deref());
    let shell = match DesktopBackend::resolve() {
        Ok(shell) => Arc::new(shell),
        Err(err) => {
            tracing::error!("cannot prepare the backend: {err}");
            std::process::exit(1);
        }
    };
    tracing::info!(
        "backend {} [{}] ({})",
        shell.origin(),
        shell.topology().as_str(),
        if shell.supervised() {
            "supervised here"
        } else {
            "external — nothing will be spawned"
        }
    );

    let origin = shell.origin().to_string();
    tauri::Builder::default()
        .plugin(
            tauri::plugin::Builder::<_>::new("navigation")
                .on_navigation(move |webview, url| {
                    webview.label() == rest::MAIN && topology::navigation_allowed(&origin, url)
                })
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            rest::open(app, rest::Wish::default());
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        .manage(deeplink::Routes::default())
        .manage(tray::TrayState::default())
        .manage(rest::Rest::default())
        .manage(shell)
        .invoke_handler(tauri::generate_handler![
            backend_origin,
            backend_status,
            select_folder
        ])
        .setup(|app| {
            app.add_capability(topology::page_capability(
                app.state::<Arc<DesktopBackend>>().origin(),
            )?)?;
            deeplink::install(app.handle());
            if let Err(error) = shortcuts::install(app.handle()) {
                tracing::warn!("global shortcut unavailable: {error}");
            }
            if let Err(error) = tray::install(app.handle()) {
                tracing::warn!("tray initialization failed: {error}");
            }
            boot(app);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if window.label() == rest::MAIN && tray::resident(app) {
                    api.prevent_close();
                    rest::close(app);
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to build Lattice AI desktop shell")
        .run(|app_handle, event| match event {
            tauri::RunEvent::Exit => stop_worker(app_handle),
            tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } if tray::resident(app_handle) => api.prevent_exit(),
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => rest::open(app_handle, rest::Wish::default()),
            _ => {}
        });
}
