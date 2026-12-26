use std::net::IpAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_auth::install_token::{LocalTokenPolicy, LOCAL_TOKEN_QUERY, LOCAL_WINDOW_QUERY};
use lattice_auth::{AuthConfig, AuthState};
use lattice_platform::shell::ui_redirects::REDIRECTS;

pub const ALLOWED_HOSTS_ENV: &str = "LATTICEAI_ALLOWED_HOSTS";
pub const HOST_REFUSED_ERROR: &str = "host_not_allowed";
pub const TOKEN_REFUSED_ERROR: &str = "local_token_required";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPolicy {
    names: Vec<String>,
    any_name: bool,
}

impl Default for HostPolicy {
    fn default() -> Self {
        Self::loopback()
    }
}

fn normalize_name(raw: &str) -> Option<String> {
    let name = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    (!name.is_empty() && !name.contains(['/', '@', ' ', '[', ']'])).then_some(name)
}

fn origin_host(origin: &str) -> Option<String> {
    let parsed = lattice_auth::origin::normalize_origin(Some(origin))?;
    normalize_name(parsed.1.trim_start_matches('[').trim_end_matches(']'))
}

pub fn host_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let inside = rest.split(']').next()?;
        return Some(inside.to_ascii_lowercase());
    }
    if raw.parse::<IpAddr>().is_ok() {
        return Some(raw.to_ascii_lowercase());
    }
    let name = match raw.rsplit_once(':') {
        Some((head, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => head,
        _ => raw,
    };
    normalize_name(name)
}

impl HostPolicy {
    pub fn loopback() -> Self {
        Self {
            names: vec!["localhost".into()],
            any_name: false,
        }
    }

    pub fn with_names<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for name in names {
            if let Some(name) = normalize_name(name.as_ref()) {
                if !self.names.contains(&name) {
                    self.names.push(name);
                }
            }
        }
        self
    }

    pub fn from_auth(config: &AuthConfig, explicit: Option<&str>) -> Self {
        let explicit: Vec<String> = explicit
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect();
        let mut policy = Self::loopback()
            .with_names([config.host.as_str()])
            .with_names(
                config
                    .csrf_trusted_origins
                    .iter()
                    .filter_map(|origin| origin_host(origin)),
            )
            .with_names(&explicit);
        policy.any_name = config.externally_reachable && explicit.is_empty();
        policy
    }

    pub fn from_env(config: &AuthConfig) -> Self {
        Self::from_auth(config, std::env::var(ALLOWED_HOSTS_ENV).ok().as_deref())
    }

    pub fn any_name(&self) -> bool {
        self.any_name
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn allows(&self, raw_host: Option<&str>) -> bool {
        let Some(raw) = raw_host.filter(|raw| !raw.trim().is_empty()) else {
            return true;
        };
        let Some(name) = host_name(raw) else {
            return false;
        };
        if name.parse::<IpAddr>().is_ok() {
            return true;
        }
        self.any_name || self.names.iter().any(|allowed| allowed == &name)
    }
}

fn request_host(request: &Request) -> Option<String> {
    request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| request.uri().authority().map(|a| a.as_str().to_string()))
}

pub async fn enforce_host(
    State(policy): State<Arc<HostPolicy>>,
    request: Request,
    next: Next,
) -> Response {
    let host = request_host(&request);
    if policy.allows(host.as_deref()) {
        return next.run(request).await;
    }
    (
        StatusCode::MISDIRECTED_REQUEST,
        Json(serde_json::json!({
            "error": HOST_REFUSED_ERROR,
            "detail": "this Lattice host only answers requests addressed to this machine \
                       (localhost, an IP literal, or a name listed in LATTICEAI_ALLOWED_HOSTS); \
                       other Host headers are refused to block DNS rebinding",
        })),
    )
        .into_response()
}

const PUBLIC_EXACT: [&str; 8] = [
    "/",
    "/app",
    "/account",
    "/manifest.json",
    "/sw.js",
    "/favicon.ico",
    "/health",
    "/host/health",
];

const PUBLIC_PREFIXES: [&str; 3] = ["/static/", "/icons/", "/app/"];

pub fn is_bootstrap_path(method: &Method, path: &str) -> bool {
    if method != Method::GET && method != Method::HEAD {
        return false;
    }
    PUBLIC_EXACT.contains(&path)
        || PUBLIC_PREFIXES
            .iter()
            .any(|prefix| path.starts_with(prefix))
        || REDIRECTS.iter().any(|route| route.path == path)
}

fn query_token(request: &Request) -> Option<String> {
    request.uri().query()?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == LOCAL_TOKEN_QUERY).then(|| value.to_string())
    })
}

pub const PAIRING_REQUIRED_HTML: &str = "<!doctype html><html lang=\"en\"><head>\
<meta charset=\"utf-8\"><title>Lattice AI — open from a paired client</title></head>\
<body style=\"font-family:system-ui,sans-serif;max-width:40rem;margin:4rem auto;line-height:1.6\">\
<h1>This Lattice host needs its access link</h1>\
<p>The local host only answers clients that hold this installation's access token. \
Open Lattice from the desktop app, or run <code>ltcai open</code> in a terminal to open \
a paired browser tab.</p>\
<p>The token lives in <code>~/.ltcai/host.json</code>; it is never sent to another site.</p>\
</body></html>";

fn token_refusal(method: &Method, path: &str) -> Response {
    if method == Method::GET && (path == "/app" || path == "/") {
        let mut response = Response::new(Body::from(PAIRING_REQUIRED_HTML));
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        return response;
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": TOKEN_REFUSED_ERROR,
            "detail": "this Lattice host requires its per-install token: send \
                       `Authorization: Bearer <token>` (the token is in ~/.ltcai/host.json), \
                       or open the app through `ltcai open` / the desktop app",
            "path": path,
        })),
    )
        .into_response()
}

const WINDOW_PAGE: &str = "<!doctype html><title>Lattice AI</title>\
<script>location.replace(location.pathname + location.hash);</script>";
const WINDOW_POLICY: &str = "default-src 'none'; \
script-src 'sha256-f9mXrZxnvYq153b7mfaWl3DxDaCXthePQxtO0B48vvY='; \
base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn asks_for_a_window(request: &Request) -> bool {
    request.uri().query().is_some_and(|query| {
        query
            .split('&')
            .any(|pair| pair.split('=').next() == Some(LOCAL_WINDOW_QUERY))
    })
}

fn paired_window(auth: &AuthState, path: &str) -> Option<Response> {
    let mut response = paired_redirect(auth, path)?;
    *response.status_mut() = StatusCode::OK;
    *response.body_mut() = Body::from(WINDOW_PAGE);
    let headers = response.headers_mut();
    headers.remove(header::LOCATION);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(WINDOW_POLICY),
    );
    Some(response)
}

fn paired_redirect(auth: &AuthState, path: &str) -> Option<Response> {
    let token = auth.install_token()?;
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::SEE_OTHER;
    let target = if path == "/" { "/app" } else { path };
    response
        .headers_mut()
        .insert(header::LOCATION, HeaderValue::from_str(target).ok()?);
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&token.cookie(auth.config().secure_cookies)).ok()?,
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    Some(response)
}

pub async fn enforce_local_token(
    State(auth): State<Arc<AuthState>>,
    request: Request,
    next: Next,
) -> Response {
    if auth.local_token_policy() != LocalTokenPolicy::Required {
        return next.run(request).await;
    }
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    if method == Method::GET && (path == "/app" || path == "/") {
        if let Some(offered) = query_token(&request) {
            let valid = auth
                .install_token()
                .is_some_and(|token| token.matches(&offered));
            if valid {
                let pair = if asks_for_a_window(&request) {
                    paired_window
                } else {
                    paired_redirect
                };
                if let Some(response) = pair(&auth, &path) {
                    return response;
                }
            }
            return token_refusal(&method, &path);
        }
    }
    if auth.local_token_satisfied(request.headers()) {
        return next.run(request).await;
    }
    if is_bootstrap_path(&method, &path) && path != "/app" && path != "/" {
        return next.run(request).await;
    }
    token_refusal(&method, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_page_may_run_only_its_own_script() {
        use base64::Engine;
        use sha2::Digest;
        let script = WINDOW_PAGE
            .split_once("<script>")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .map(|(script, _)| script)
            .unwrap_or_default();
        let sum = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(script));
        assert!(WINDOW_POLICY.contains(&format!("'sha256-{sum}'")));
    }

    use std::collections::HashMap;

    fn auth(pairs: &[(&str, &str)]) -> AuthConfig {
        let env: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        AuthConfig::from_map(&env, None)
    }

    #[test]
    fn host_names_drop_ports_brackets_and_trailing_dots() {
        assert_eq!(host_name("LOCALHOST:4825").as_deref(), Some("localhost"));
        assert_eq!(host_name("localhost.").as_deref(), Some("localhost"));
        assert_eq!(host_name("[::1]:4825").as_deref(), Some("::1"));
        assert_eq!(host_name("127.0.0.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(host_name("::1").as_deref(), Some("::1"));
        assert_eq!(
            host_name("brain.example.org").as_deref(),
            Some("brain.example.org")
        );
        assert_eq!(host_name(""), None);
        assert_eq!(host_name("a b"), None);
        assert_eq!(host_name("user@evil"), None);
    }

    #[test]
    fn the_loopback_policy_admits_this_machine_and_refuses_a_rebound_name() {
        let policy = HostPolicy::loopback();
        for allowed in [
            None,
            Some(""),
            Some("localhost:4825"),
            Some("127.0.0.1:4825"),
            Some("[::1]:4825"),
            Some("192.168.1.20:4825"),
        ] {
            assert!(policy.allows(allowed), "{allowed:?}");
        }
        for refused in ["rebind.evil.example:4825", "evil.localhost.attacker", "a b"] {
            assert!(!policy.allows(Some(refused)), "{refused}");
        }
        assert!(!policy.any_name());
        assert_eq!(HostPolicy::default(), policy);
    }

    #[test]
    fn the_auth_config_and_the_explicit_list_extend_the_names() {
        let config = auth(&[(
            "LATTICEAI_CSRF_TRUSTED_ORIGINS",
            "https://brain.example.org, not a url",
        )]);
        let policy = HostPolicy::from_auth(&config, Some(" tunnel.example.net , "));
        assert!(policy.allows(Some("brain.example.org")));
        assert!(policy.allows(Some("tunnel.example.net:443")));
        assert!(!policy.allows(Some("other.example")));
        assert!(policy.names().contains(&"localhost".to_string()));

        let reachable = auth(&[("LATTICEAI_HOST", "0.0.0.0")]);
        let open = HostPolicy::from_auth(&reachable, None);
        assert!(open.any_name());
        assert!(open.allows(Some("anything.example")));
        let pinned = HostPolicy::from_auth(&reachable, Some("lan.example"));
        assert!(!pinned.any_name());
        assert!(!pinned.allows(Some("anything.example")));
        assert!(pinned.allows(Some("lan.example")));
    }

    #[test]
    fn only_shell_assets_and_health_bootstrap_without_a_token() {
        for path in [
            "/app",
            "/static/app/x.js",
            "/icons/a.png",
            "/host/health",
            "/chat",
        ] {
            assert!(is_bootstrap_path(&Method::GET, path), "{path}");
        }
        assert!(is_bootstrap_path(&Method::HEAD, "/health"));
        assert!(!is_bootstrap_path(&Method::POST, "/app"));
        for path in [
            "/api/network-boundary",
            "/host/status",
            "/rust/search/keyword",
            "/v1/models",
        ] {
            assert!(!is_bootstrap_path(&Method::GET, path), "{path}");
        }
    }
}
