//! Screens of packs, on a port of their own so that they share nothing with the application.

use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::extract::{Path as Parameter, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use lattice_packs::packs::Packs;
use tokio::sync::OnceCell;

/// Ports that the desktop application lets a frame show.
pub const PORTS: std::ops::RangeInclusive<u16> = 4845..=4854;

/// Serves the screens once the first one is needed.
#[derive(Default)]
pub struct Screens {
    origin: OnceCell<Option<String>>,
}

impl Screens {
    /// Origin of the screens. `None` when every port is taken.
    pub async fn origin(&self, packs: &Arc<Packs>) -> Option<&str> {
        self.origin
            .get_or_init(|| open(Arc::clone(packs)))
            .await
            .as_deref()
    }
}

async fn open(packs: Arc<Packs>) -> Option<String> {
    for port in PORTS {
        let Ok(listener) = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await else {
            continue;
        };
        let host = format!("127.0.0.1:{port}");
        let service = router(packs, &host);
        tasks::spawn_service(
            "pack-screens",
            WorkClass::Maintenance,
            crate::gateway::serve_screens(listener, service),
        );
        return Some(format!("http://{host}"));
    }
    tracing::warn!("no port is free for the screens of packs");
    None
}

/// Routes of the separate origin. `host` is the only name it answers to.
pub fn router(packs: Arc<Packs>, host: &str) -> Router {
    Router::new()
        .route("/plugins/{pack_id}/{*path}", get(file))
        .with_state(packs)
        .layer(from_fn_with_state(Arc::<str>::from(host), guard))
}

async fn file(
    State(packs): State<Arc<Packs>>,
    Parameter((id, path)): Parameter<(String, String)>,
) -> Response {
    let read = tokio::task::spawn_blocking(move || packs.screen_file(&id, &path)).await;
    match read {
        Ok(Ok((media_type, content))) => {
            ([(header::CONTENT_TYPE, media_type)], content).into_response()
        }
        Ok(Err(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Keeps a page from loading, sending or opening anything beyond its own files.
async fn guard(State(host): State<Arc<str>>, request: Request, next: Next) -> Response {
    let asked = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if asked != Some(&*host) {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    let mut response = next.run(request).await;
    let own = format!("http://{host}");
    let policy = format!(
        "default-src 'none'; script-src {own}; style-src {own}; img-src {own} data: blob:; \
         font-src {own}; connect-src 'none'; form-action 'none'; base-uri 'none'; \
         frame-ancestors http://127.0.0.1:* http://localhost:* tauri://localhost \
         http://tauri.localhost; sandbox allow-scripts"
    );
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, policy.as_str()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        if let Ok(value) = value.parse() {
            headers.insert(name, value);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_application_lets_a_frame_show_exactly_these_ports() {
        let policy = lattice_platform::shell::static_ui::PRODUCTION_CSP;
        let rule = policy
            .split("; ")
            .find_map(|rule| rule.strip_prefix("frame-src "));
        let ports: Vec<String> = PORTS
            .map(|port| format!("http://127.0.0.1:{port}"))
            .collect();
        assert_eq!(rule, Some(ports.join(" ").as_str()));
    }
}
