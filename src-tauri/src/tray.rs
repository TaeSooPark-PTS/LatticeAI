use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use lattice_egress::header::{COOKIE, ORIGIN};
use lattice_host::supervisor::proxy_client;
use serde_json::Value;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Url, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::backend::DesktopBackend;
use crate::light::{self, Face, Light};
use crate::{deeplink, topology};

#[derive(Default)]
pub(crate) struct TrayState {
    resident: AtomicBool,
    quitting: AtomicBool,
    paused: tokio::sync::Mutex<BTreeSet<String>>,
    light: OnceLock<Arc<Light>>,
}

pub(crate) fn minimize_on_close(resident: bool, quitting: bool) -> bool {
    resident && !quitting
}

pub(crate) fn resident(app: &AppHandle) -> bool {
    let state = app.state::<TrayState>();
    minimize_on_close(
        state.resident.load(Ordering::Relaxed),
        state.quitting.load(Ordering::Relaxed),
    )
}

pub(crate) fn raise(app: &AppHandle) -> Option<WebviewWindow> {
    let window = app.get_webview_window("main")?;
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    Some(window)
}

fn notify(app: &AppHandle, text: impl Into<String>) {
    app.dialog().message(text).title("Lattice AI").show(|_| {});
}

pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    let now = MenuItem::with_id(app, "now", "Not running yet", false, None::<&str>)?;
    let stop = MenuItem::with_id(
        app,
        "stop",
        "Stop Screen and Microphone",
        false,
        None::<&str>,
    )?;
    let go_on = MenuItem::with_id(app, "go_on", "Let It Go On", false, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let open = MenuItem::with_id(app, "brain", "Open Brain", true, None::<&str>)?;
    let capture = MenuItem::with_id(app, "capture", "Quick Capture", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause Watchers", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "Resume Watchers", false, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "Status", true, None::<&str>)?;
    let restart = MenuItem::with_id(
        app,
        "restart",
        "Restart Backend",
        app.state::<Arc<DesktopBackend>>().supervised(),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &now, &stop, &go_on, &line, &open, &capture, &pause, &resume, &status, &restart, &quit,
        ],
    )?;
    let tray = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("Lattice AI")
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "stop" | "go_on" => {
                if let Some(light) = app.state::<TrayState>().light.get() {
                    if event.id().as_ref() == "stop" {
                        light.stop();
                    } else {
                        light.resume();
                    }
                }
            }
            "brain" => deeplink::open(app, "/brain".into()),
            "capture" => deeplink::open(app, "/capture".into()),
            "pause" | "resume" => {
                let pausing = event.id().as_ref() == "pause";
                let app = app.clone();
                let resume = resume.clone();
                tauri::async_runtime::spawn(async move {
                    let result = toggle_watchers(&app, pausing).await;
                    let state = app.state::<TrayState>();
                    let has_paused = !state.paused.lock().await.is_empty();
                    let _ = resume.set_enabled(has_paused);
                    if let Err(error) = result {
                        notify(&app, error);
                    }
                });
            }
            "status" | "restart" => backend_action(app, event.id().as_ref() == "restart"),
            "quit" => {
                app.state::<TrayState>()
                    .resident
                    .store(false, Ordering::Relaxed);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                raise(tray.app_handle());
            }
        });
    let tray = if let Some(icon) = app.default_window_icon() {
        tray.icon(icon.clone())
    } else {
        tray
    };
    let tray = tray.build(app)?;
    let handle = app.clone();
    let light = Light::new(move |face| {
        let (tray, now, stop, go_on) = (tray.clone(), now.clone(), stop.clone(), go_on.clone());
        let icon = icon_of(&handle, &face);
        let shown = handle.run_on_main_thread(move || {
            let _ = now.set_text(&face.line);
            let _ = stop.set_enabled(!face.stopped);
            let _ = go_on.set_enabled(face.stopped);
            show(&tray, &face, icon);
        });
        if let Err(error) = shown {
            tracing::warn!("the screen light could not change: {error}");
        }
    });
    let follower = Arc::clone(&light);
    app.state::<Arc<DesktopBackend>>()
        .on_switch(move |switch| follower.follow(switch));
    let _ = app.state::<TrayState>().light.set(light);
    let requested = std::env::var("LATTICEAI_DESKTOP_RESIDENT").ok();
    app.state::<TrayState>().resident.store(
        requested
            .as_deref()
            .is_none_or(|value| topology::flag_is_on(Some(value))),
        Ordering::Relaxed,
    );
    Ok(())
}

fn icon_of(app: &AppHandle, face: &Face) -> Option<Image<'static>> {
    let plain = app.default_window_icon()?;
    let (width, height) = (plain.width(), plain.height());
    let rgba = match face.mark {
        Some(mark) => light::dotted(plain.rgba(), width, height, mark),
        None => plain.rgba().to_vec(),
    };
    Some(Image::new_owned(rgba, width, height))
}

fn show(tray: &TrayIcon, face: &Face, icon: Option<Image<'static>>) {
    let done = tray
        .set_icon(icon)
        .and_then(|()| tray.set_tooltip(Some(format!("Lattice AI. {}", face.line))));
    if let Err(error) = done {
        tracing::warn!("the screen light could not change: {error}");
    }
}

fn backend_action(app: &AppHandle, restart: bool) {
    let app = app.clone();
    let shell = Arc::clone(&app.state::<Arc<DesktopBackend>>());
    tauri::async_runtime::spawn(async move {
        if restart {
            match shell.restart().await {
                Ok(_) => notify(&app, "Backend restarted."),
                Err(error) => notify(&app, error),
            }
        } else {
            let status = shell.status().await;
            let worker = if status.healthy {
                "ready"
            } else if status.running {
                "starting"
            } else {
                "idle"
            };
            let message = status
                .gateway_error
                .unwrap_or_else(|| format!("Gateway {}\nWorker {worker}", status.origin));
            notify(&app, message);
        }
    });
}

async fn toggle_watchers(app: &AppHandle, pausing: bool) -> Result<(), String> {
    let state = app.state::<TrayState>();
    let mut paused = state.paused.lock().await;
    let shell = app.state::<Arc<DesktopBackend>>();
    let origin = Url::parse(shell.origin()).map_err(|error| error.to_string())?;
    let window = app
        .get_webview_window("main")
        .ok_or("Main window is unavailable")?;
    let session = window
        .cookies_for_url(origin.clone())
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|cookie| cookie.name() == "session_token")
        .map(|cookie| format!("session_token={}", cookie.value()));
    let client = proxy_client().map_err(|error| error.to_string())?;
    let dashboard = origin
        .join("/workspace/indexing")
        .map_err(|error| error.to_string())?;
    let token = shell.access_token();
    let mut request = client
        .get(dashboard.clone())
        .timeout(Duration::from_secs(5));
    if let Some(cookie) = &session {
        request = request.header(COOKIE, cookie);
    }
    if let Some(token) = &token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .and_then(|response| response.error_for_status().map_err(Into::into))
        .map_err(|error| error.to_string())?;
    let sources: Value = response.json().await.map_err(|error| error.to_string())?;
    let enabled = |item: &&Value| item["watch_enabled"].as_bool() == Some(pausing);
    let ids: Vec<_> = sources["sources"]
        .as_array()
        .ok_or("Indexing sources are unavailable")?
        .iter()
        .filter(enabled)
        .filter_map(|item| item["id"].as_str())
        .filter(|id| !id.is_empty() && !matches!(*id, "." | ".."))
        .filter(|id| pausing || paused.contains(*id))
        .collect();
    if !pausing {
        paused.retain(|id| ids.iter().any(|source| *source == id));
    }
    let mut failed = 0;
    for id in ids {
        let mut target = dashboard.clone();
        target
            .path_segments_mut()
            .map_err(|_| "Invalid backend URL")?
            .extend([id, if pausing { "pause" } else { "resume" }]);
        let mut request = client
            .post(target)
            .header(ORIGIN, origin.origin().ascii_serialization())
            .header("x-lattice-client", "desktop")
            .timeout(Duration::from_secs(5));
        if let Some(cookie) = &session {
            request = request.header(COOKIE, cookie);
        }
        if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        let successful = request
            .send()
            .await
            .is_ok_and(|reply| reply.status().is_success());
        if !successful {
            failed += 1;
        } else if pausing {
            paused.insert(id.to_string());
        } else {
            paused.remove(id);
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("Could not update {failed} watcher(s)."))
    }
}
