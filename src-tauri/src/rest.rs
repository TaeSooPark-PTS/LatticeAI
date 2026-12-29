//! Gives back the memory of the page while the app stays only in the tray.
//!
//! Closing the window hides it at once. Then the page is asked whether it may go. It says no while
//! an answer, a voice talk, a recording or an upload runs, and while it holds input that it cannot
//! bring back. When it says yes it also hands over what it shows, and the window is destroyed. The
//! next opening makes a new window and gives that back to the page. All of it stays in memory.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Url,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::backend::DesktopBackend;
use crate::{deeplink, tray};

pub(crate) const MAIN: &str = "main";

const FIRST_ASK: Duration = Duration::from_secs(5);
const NEXT_ASK: Duration = Duration::from_secs(15);
const ANSWER: Duration = Duration::from_secs(5);
const LOADING: Duration = Duration::from_millis(250);
const LOADING_TRIES: u32 = 40;

/// What the person wants to see when the window opens.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Wish {
    pub route: Option<String>,
    pub command: bool,
}

impl Wish {
    fn is_plain(&self) -> bool {
        self.route.is_none() && !self.command
    }

    fn and(self, later: Self) -> Self {
        Self {
            route: later.route.or(self.route),
            command: self.command || later.command,
        }
    }
}

/// Where the window was. Windows counts one desktop in physical pixels, macOS and Linux in logical
/// ones.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    maximized: bool,
    fullscreen: bool,
}

struct Kept {
    place: Option<Place>,
    page: Value,
    session: Option<String>,
}

#[derive(Default)]
struct State {
    /// Counts openings and closings, so that an old question cannot destroy a window in use.
    turn: u64,
    place: Option<Place>,
    kept: Option<Kept>,
    building: Option<Wish>,
}

#[derive(Default)]
pub(crate) struct Rest(Mutex<State>);

impl Rest {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Deserialize)]
struct Answer {
    hold: bool,
    #[serde(default)]
    page: Value,
}

/// Reads what the page said. Returns nothing when the page must stay.
fn given(answer: &str) -> Option<Value> {
    let answer: Answer = serde_json::from_str(answer).ok()?;
    (!answer.hold && answer.page.is_object()).then_some(answer.page)
}

fn is_app(url: &Url, origin: &str) -> bool {
    Url::parse(origin).is_ok_and(|origin| origin.origin() == url.origin()) && url.path() == "/app"
}

/// Hides the window, and lets the page go when it may.
pub(crate) fn close(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN) else {
        return;
    };
    let turn = {
        let rest = app.state::<Rest>();
        let mut state = rest.state();
        state.turn += 1;
        state.place = place_of(&window);
        state.turn
    };
    let _ = window.hide();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_ASK).await;
        while app.state::<Rest>().state().turn == turn {
            if let Some(page) = ask(&app).await {
                let origin = Url::parse(app.state::<Arc<DesktopBackend>>().origin()).ok();
                let session = origin.and_then(|origin| session(&app, &origin));
                let handle = app.clone();
                let done = app.run_on_main_thread(move || let_go(&handle, turn, page, session));
                if done.is_ok() {
                    return;
                }
            }
            tokio::time::sleep(NEXT_ASK).await;
        }
    });
}

async fn ask(app: &AppHandle) -> Option<Value> {
    if !deeplink::is_ready(app) {
        return None;
    }
    let window = app.get_webview_window(MAIN)?;
    let origin = app.state::<Arc<DesktopBackend>>().origin().to_string();
    if !is_app(&window.url().ok()?, &origin) {
        return None;
    }
    given(&said(&window, "window.latticeRest?.ask() ?? { hold: true }").await?)
}

async fn said(window: &WebviewWindow, script: &str) -> Option<String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = Mutex::new(Some(sender));
    window
        .eval_with_callback(script, move |answer| {
            let sender = sender.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(sender) = sender {
                let _ = sender.send(answer);
            }
        })
        .ok()?;
    tokio::time::timeout(ANSWER, receiver).await.ok()?.ok()
}

fn let_go(app: &AppHandle, turn: u64, page: Value, session: Option<String>) {
    let rest = app.state::<Rest>();
    let mut state = rest.state();
    let Some(window) = app.get_webview_window(MAIN) else {
        return;
    };
    if state.turn != turn {
        return;
    }
    match window.destroy() {
        Ok(()) => {
            state.kept = Some(Kept {
                place: state.place,
                page,
                session,
            });
            tracing::info!("the page is closed while the app stays in the tray");
        }
        Err(error) => tracing::warn!("the hidden page could not be closed: {error}"),
    }
}

/// Shows the window, and makes a new one when the page was let go.
pub(crate) fn open(app: &AppHandle, wish: Wish) {
    let handle = app.clone();
    let opened = app.run_on_main_thread(move || {
        let rest = handle.state::<Rest>();
        let mut state = rest.state();
        state.turn += 1;
        if let Some(waiting) = state.building.take() {
            state.building = Some(waiting.and(wish));
            return;
        }
        if let Some(window) = handle.get_webview_window(MAIN) {
            drop(state);
            raise(&window);
            follow(&handle, window, wish, 1);
            return;
        }
        state.building = Some(Wish::default());
        let kept = state.kept.take();
        drop(state);
        // WHY: on Windows a window made inside an event handler of the main thread never finishes.
        tauri::async_runtime::spawn(async move { build(&handle, kept, wish).await });
    });
    if let Err(error) = opened {
        tracing::warn!("the window could not be opened: {error}");
    }
}

fn raise(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// Takes an open page to the wish without loading it again, so that it keeps what it holds.
fn follow(app: &AppHandle, window: WebviewWindow, wish: Wish, tries: u32) {
    if wish.is_plain() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let shell = Arc::clone(&app.state::<Arc<DesktopBackend>>());
        let script = format!(
            "window.latticeRest?.go({}, {}) ?? false",
            json!(wish.route),
            wish.command
        );
        let mut went = false;
        for attempt in 0..tries {
            if attempt > 0 {
                tokio::time::sleep(LOADING).await;
            }
            let on_app = window.url().is_ok_and(|url| is_app(&url, shell.origin()));
            went = on_app && said(&window, &script).await.as_deref() == Some("true");
            if went {
                break;
            }
        }
        if !went && wish.route.is_some() {
            deeplink::navigate(&window, &shell, wish.route.as_deref());
        }
    });
}

async fn build(app: &AppHandle, kept: Option<Kept>, wish: Wish) {
    let page = kept.as_ref().map_or(&Value::Null, |kept| &kept.page);
    let made = make(app, page, &wish);
    let window = match made {
        Ok(window) => window,
        Err(error) => {
            tracing::error!("the window could not be made again: {error}");
            tray::notify(app, "The window could not be opened. Please try again.");
            let rest = app.state::<Rest>();
            let mut state = rest.state();
            state.kept = kept;
            state.building = None;
            return;
        }
    };
    if let Some(place) = kept.and_then(|kept| kept.place) {
        put_back(&window, place);
    }
    raise(&window);
    let later = app.state::<Rest>().state().building.take();
    if let Some(wish) = later {
        follow(app, window, wish, LOADING_TRIES);
    }
}

fn make(app: &AppHandle, page: &Value, wish: &Wish) -> Result<WebviewWindow, String> {
    let shell = Arc::clone(&app.state::<Arc<DesktopBackend>>());
    let route = wish.route.as_deref().or(page["route"].as_str());
    let url = deeplink::address(&shell, route.filter(|route| !route.is_empty()))
        .ok_or("the address of the app is not valid")?;
    let windows = &app.config().app.windows;
    let mut config = windows
        .iter()
        .find(|window| window.label == MAIN)
        .cloned()
        .ok_or("the main window is not configured")?;
    config.url = WebviewUrl::External(url);
    config.visible = false;
    let turn = app.state::<Rest>().state().turn;
    let (started, told) = (Instant::now(), AtomicBool::new(false));
    let origin = shell.origin().to_string();
    WebviewWindowBuilder::from_config(app, &config)
        .and_then(|builder| {
            builder
                .initialization_script(resume(shell.origin(), turn, page, wish.command))
                .on_page_load(move |_, load| {
                    if load.event() == PageLoadEvent::Finished
                        && is_app(load.url(), &origin)
                        && !told.swap(true, Ordering::Relaxed)
                    {
                        tracing::info!(
                            "the page loaded again after {} ms",
                            started.elapsed().as_millis()
                        );
                    }
                })
                .build()
        })
        .map_err(|error| error.to_string())
}

/// The script that hands the page its state. Only the app itself at its own address gets it.
fn resume(origin: &str, turn: u64, page: &Value, command: bool) -> String {
    let state = json!({ "id": turn.to_string(), "page": page, "command": command });
    format!(
        "if (location.origin === {} && location.pathname === \"/app\") window.__LATTICE_RESUME__ = {state};",
        json!(origin.trim_end_matches('/'))
    )
}

fn place_of(window: &WebviewWindow) -> Option<Place> {
    let position = window.outer_position().ok()?;
    let size = window.inner_size().ok()?;
    let scale = scale_of(window.scale_factor().ok()?);
    Some(Place {
        x: f64::from(position.x) / scale,
        y: f64::from(position.y) / scale,
        width: f64::from(size.width) / scale,
        height: f64::from(size.height) / scale,
        maximized: !cfg!(target_os = "macos") && window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    })
}

fn scale_of(factor: f64) -> f64 {
    if cfg!(windows) {
        1.0
    } else {
        factor
    }
}

/// Whether the middle of the title bar is on one of the screens, given as x, y, width and height.
fn reachable(place: &Place, screens: &[[f64; 4]]) -> bool {
    let (x, y) = (place.x + place.width / 2.0, place.y + 16.0);
    screens.iter().any(|[left, top, width, height]| {
        (*left..left + width).contains(&x) && (*top..top + height).contains(&y)
    })
}

fn put_back(window: &WebviewWindow, place: Place) {
    let screens: Vec<[f64; 4]> = window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|screen| {
            let scale = scale_of(screen.scale_factor());
            let (at, size) = (screen.position(), screen.size());
            [
                f64::from(at.x) / scale,
                f64::from(at.y) / scale,
                f64::from(size.width) / scale,
                f64::from(size.height) / scale,
            ]
        })
        .collect();
    let known = reachable(&place, &screens);
    let position = || {
        if cfg!(windows) {
            window.set_position(PhysicalPosition::new(place.x, place.y))
        } else {
            window.set_position(LogicalPosition::new(place.x, place.y))
        }
    };
    let size = || {
        if cfg!(windows) {
            window.set_size(PhysicalSize::new(place.width, place.height))
        } else {
            window.set_size(LogicalSize::new(place.width, place.height))
        }
    };
    let steps = [
        known.then(position),
        (!place.maximized && !place.fullscreen).then(size),
        // WHY: a move to a screen with another scale changes the size, and the size the place.
        (known && !place.maximized).then(position),
        place.maximized.then(|| window.maximize()),
        place.fullscreen.then(|| window.set_fullscreen(true)),
    ];
    for error in steps.into_iter().flatten().filter_map(Result::err) {
        tracing::warn!("the window could not go back to its place: {error}");
    }
}

/// The sign-in of the page, also while the page is closed.
pub(crate) fn session(app: &AppHandle, origin: &Url) -> Option<String> {
    let Some(window) = app.get_webview_window(MAIN) else {
        let rest = app.state::<Rest>();
        let state = rest.state();
        return state.kept.as_ref()?.session.clone();
    };
    window
        .cookies_for_url(origin.clone())
        .ok()?
        .into_iter()
        .find(|cookie| cookie.name() == "session_token")
        .map(|cookie| format!("session_token={}", cookie.value()))
}

#[cfg(test)]
#[path = "rest_tests.rs"]
mod tests;
