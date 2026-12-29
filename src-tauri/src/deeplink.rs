use std::sync::Mutex;

use tauri::{AppHandle, Manager, Url, WebviewWindow};
use tauri_plugin_deep_link::DeepLinkExt;

use crate::backend::DesktopBackend;
use crate::rest;

#[derive(Default)]
pub(crate) struct Routes(Mutex<Navigation>);

#[derive(Default)]
struct Navigation {
    ready: bool,
    pending: Option<String>,
}

pub(crate) fn route(raw: &str) -> Option<String> {
    let target = raw.strip_prefix("lattice://")?;
    let (destination, path) = target.split_once('/').unwrap_or((target, ""));
    match (destination, path) {
        ("chat", "") => Some("/chat".into()),
        ("capture", "") => Some("/capture".into()),
        ("review", "") => Some("/review".into()),
        ("node", id)
            if !id.is_empty()
                && id.len() <= 200
                && !matches!(id, "." | "..")
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte)) =>
        {
            Some(format!("/knowledge-graph?node={id}"))
        }
        _ => None,
    }
}

pub(crate) fn address(shell: &DesktopBackend, route: Option<&str>) -> Option<Url> {
    let mut url = Url::parse(&shell.app_url()).ok()?;
    url.set_fragment(route);
    Some(url)
}

pub(crate) fn navigate(window: &WebviewWindow, shell: &DesktopBackend, route: Option<&str>) {
    if let Some(url) = address(shell, route) {
        if let Err(error) = window.navigate(url) {
            eprintln!("lattice-ai-desktop: navigation failed: {error}");
        }
    }
}

pub(crate) fn open(app: &AppHandle, route: String) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let routes = handle.state::<Routes>();
        {
            let mut state = routes.0.lock().unwrap_or_else(|error| error.into_inner());
            if !state.ready {
                state.pending = Some(route);
                return;
            }
        }
        rest::open(
            &handle,
            rest::Wish {
                route: Some(route),
                command: false,
            },
        );
    });
}

pub(crate) fn is_ready(app: &AppHandle) -> bool {
    let routes = app.state::<Routes>();
    let state = routes.0.lock().unwrap_or_else(|error| error.into_inner());
    state.ready
}

pub(crate) fn ready(app: &AppHandle, window: WebviewWindow) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let routes = handle.state::<Routes>();
        let next = {
            let mut state = routes.0.lock().unwrap_or_else(|error| error.into_inner());
            state.ready = true;
            state.pending.take()
        };
        let shell = handle.state::<std::sync::Arc<DesktopBackend>>();
        navigate(&window, &shell, next.as_deref());
    });
}

pub(crate) fn install(app: &AppHandle) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if let Err(error) = app.deep_link().register_all() {
        eprintln!("lattice-ai-desktop: deep-link registration failed: {error}");
    }
    let handle = app.clone();
    app.deep_link().on_open_url(move |event| {
        for destination in event
            .urls()
            .into_iter()
            .filter_map(|url| route(url.as_str()))
        {
            open(&handle, destination);
        }
    });
    if let Ok(Some(urls)) = app.deep_link().get_current() {
        for destination in urls.iter().filter_map(|url| route(url.as_str())) {
            open(app, destination);
        }
    }
}
