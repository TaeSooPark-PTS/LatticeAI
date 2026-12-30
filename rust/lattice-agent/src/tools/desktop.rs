#[cfg(test)]
use std::net::IpAddr;
use std::time::Duration;

use lattice_egress::proxy::carried_here;
use serde_json::{json, Map, Value};

use crate::tools::args;
use crate::tools::sandbox::ToolError;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

const INSPECT_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(not(test))]
pub fn bridge_url() -> Result<Option<String>, ToolError> {
    Ok(None)
}
#[cfg(test)]
pub fn bridge_url() -> Result<Option<String>, ToolError> {
    let raw = match std::env::var("LATTICEAI_COMPUTER_BRIDGE_URL") {
        Ok(val) => val,
        Err(_) => return Ok(None),
    };
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some((scheme_raw, after_scheme)) = trimmed.split_once("://") else {
        return Err(ToolError::tool(
            "LATTICEAI_COMPUTER_BRIDGE_URL must use http:// or https:// on loopback.",
        ));
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ToolError::tool(format!(
            "LATTICEAI_COMPUTER_BRIDGE_URL scheme '{scheme}' is not allowed."
        )));
    }
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(ToolError::tool(
            "LATTICEAI_COMPUTER_BRIDGE_URL contains an invalid authority.",
        ));
    }

    let host = if authority.starts_with('[') {
        let Some(close_idx) = authority.find(']') else {
            return Err(ToolError::tool(
                "LATTICEAI_COMPUTER_BRIDGE_URL has a malformed IPv6 host.",
            ));
        };
        let rest = &authority[close_idx + 1..];
        if !rest.is_empty() {
            let Some(port_str) = rest.strip_prefix(':') else {
                return Err(ToolError::tool(
                    "LATTICEAI_COMPUTER_BRIDGE_URL has an invalid authority after IPv6 host.",
                ));
            };
            let port = port_str.parse::<u16>().map_err(|_| {
                ToolError::tool("LATTICEAI_COMPUTER_BRIDGE_URL has an invalid port.")
            })?;
            if port == 0 {
                return Err(ToolError::tool(
                    "LATTICEAI_COMPUTER_BRIDGE_URL port cannot be 0.",
                ));
            }
        }
        authority[1..close_idx].to_ascii_lowercase()
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if h.contains(':') || h.is_empty() {
            return Err(ToolError::tool(
                "LATTICEAI_COMPUTER_BRIDGE_URL has an invalid host.",
            ));
        }
        let port = port_str
            .parse::<u16>()
            .map_err(|_| ToolError::tool("LATTICEAI_COMPUTER_BRIDGE_URL has an invalid port."))?;
        if port == 0 {
            return Err(ToolError::tool(
                "LATTICEAI_COMPUTER_BRIDGE_URL port cannot be 0.",
            ));
        }
        h.to_ascii_lowercase()
    } else {
        authority.to_ascii_lowercase()
    };

    let clean_host = host.trim_end_matches('.');
    let is_loopback = clean_host == "localhost"
        || clean_host
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if !is_loopback {
        return Err(ToolError::tool(format!(
            "LATTICEAI_COMPUTER_BRIDGE_URL must target a loopback host (127.0.0.1, localhost, or [::1]), got '{clean_host}'."
        )));
    }
    Ok(Some(trimmed.to_string()))
}

fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn bridge_post_act(base: &str, payload: Value) -> Result<Value, ToolError> {
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalBridge,
    )
    .timeout(INSPECT_TIMEOUT)
    .build()
    .map_err(|err| ToolError::tool(err.to_string()))?;
    let body_bytes =
        serde_json::to_vec(&payload).map_err(|err| ToolError::tool(err.to_string()))?;
    let response = client
        .post(format!("{base}/ui/act"))
        .header("content-type", "application/json")
        .body(body_bytes)
        .send()
        .await
        .map_err(|err| ToolError::tool(format!("computer bridge /ui/act failed: {err}")))?;
    let status = response.status();
    let bytes = response
        .bytes()
        .await
        .map_err(|err| ToolError::tool(format!("computer bridge response unreadable: {err}")))?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&bytes);
        return Err(ToolError::tool(format!(
            "computer bridge /ui/act returned {}: {}",
            status.as_u16(),
            text.trim()
        )));
    }
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    let mut merged = match payload {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if let Value::Object(resp_map) = parsed {
        for (k, v) in resp_map {
            merged.insert(k, v);
        }
    }
    merged.insert("mode".into(), json!("bridge"));
    Ok(Value::Object(merged))
}

async fn query_macos_frontmost_app() -> Option<String> {
    let mut child = tokio::process::Command::new("/usr/bin/osascript");
    child
        .env_clear()
        .stdin(std::process::Stdio::null())
        .args([
            "-e",
            "tell application \"System Events\" to get name of first application process whose frontmost is true",
        ])
        .kill_on_drop(true);
    let output = tokio::time::timeout(INSPECT_TIMEOUT, child.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

pub async fn computer_ui_inspect(args: &Map<String, Value>) -> Result<Value, ToolError> {
    let app_filter = args
        .get("app")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(base) = bridge_url()? {
        let url = match app_filter {
            Some(app) => format!("{base}/ui/inspect?app={}", encode_query_component(app)),
            None => format!("{base}/ui/inspect"),
        };
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalBridge,
        )
        .timeout(INSPECT_TIMEOUT)
        .build()
        .map_err(|err| ToolError::tool(err.to_string()))?;
        let response =
            client.get(&url).send().await.map_err(|err| {
                ToolError::tool(format!("computer bridge /ui/inspect failed: {err}"))
            })?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|err| {
            ToolError::tool(format!(
                "computer bridge /ui/inspect response unreadable: {err}"
            ))
        })?;
        if !status.is_success() {
            let text = String::from_utf8_lossy(&bytes);
            return Err(ToolError::tool(format!(
                "computer bridge /ui/inspect returned {}: {}",
                status.as_u16(),
                text.trim()
            )));
        }
        let parsed: Value = serde_json::from_slice(&bytes).map_err(|err| {
            ToolError::tool(format!(
                "computer bridge /ui/inspect returned invalid JSON: {err}"
            ))
        })?;
        let mut obj = parsed.as_object().cloned().unwrap_or_default();
        obj.insert("available".into(), json!(true));
        obj.insert("mode".into(), json!("bridge"));
        obj.entry("frontmost_app".to_string())
            .or_insert_with(|| json!(app_filter.unwrap_or("")));
        obj.entry("window_title".to_string())
            .or_insert_with(|| json!(""));
        obj.entry("screen_size".to_string())
            .or_insert_with(|| json!({"width": 0, "height": 0}));
        if !obj.get("elements").is_some_and(Value::is_array) {
            obj.insert("elements".into(), json!([]));
        }
        return Ok(Value::Object(obj));
    }

    if std::env::consts::OS == "macos" {
        let frontmost = query_macos_frontmost_app()
            .await
            .or_else(|| app_filter.map(str::to_string))
            .unwrap_or_default();
        return Ok(json!({
            "available": false,
            "mode": "osascript_limited",
            "frontmost_app": frontmost,
            "window_title": "",
            "screen_size": {"width": 0, "height": 0},
            "elements": [],
            "note": "Accessibility element tree requires LATTICEAI_COMPUTER_BRIDGE_URL or macOS Accessibility permissions.",
        }));
    }

    Ok(json!({
        "available": false,
        "mode": "unsupported",
        "frontmost_app": app_filter.unwrap_or(""),
        "window_title": "",
        "screen_size": {"width": 0, "height": 0},
        "elements": [],
        "note": "UI accessibility inspection is not supported on this platform without LATTICEAI_COMPUTER_BRIDGE_URL.",
    }))
}

fn opener(target: &str, app: Option<&str>) -> Vec<String> {
    let owned = |values: &[&str]| values.iter().map(|value| (*value).to_string()).collect();
    match std::env::consts::OS {
        "macos" => match app {
            Some(app) if !app.is_empty() => vec![
                "open".into(),
                "-a".into(),
                app.to_string(),
                target.to_string(),
            ],
            Some(_) | None => vec!["open".into(), target.to_string()],
        },
        "windows" => {
            let mut command: Vec<String> = owned(&["cmd", "/c", "start", ""]);
            command.push(target.to_string());
            command
        }
        _ => vec!["xdg-open".into(), target.to_string()],
    }
}

/// WHY: `cmd /c start` would run what follows an `&` in an address.
fn page_opener(address: &str, app: &str) -> Vec<String> {
    if cfg!(windows) {
        ["rundll32", "url.dll,FileProtocolHandler", address]
            .map(str::to_string)
            .to_vec()
    } else {
        opener(address, Some(app))
    }
}

fn has_control_char(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn validate_opener_command<'a>(
    command: &'a [String],
    failure: &str,
) -> Result<(&'a str, &'a [String]), ToolError> {
    let Some((program, rest)) = command.split_first() else {
        return Err(ToolError::tool(format!("{failure}: empty opener command")));
    };
    if rest.is_empty() || rest.iter().any(|arg| has_control_char(arg)) {
        return Err(ToolError::tool(format!(
            "{failure}: invalid opener arguments"
        )));
    }
    match program.as_str() {
        "open" | "/usr/bin/open" => {
            let valid = match rest {
                [target] => !target.is_empty() && !target.starts_with('-'),
                [flag, app] => flag == "-a" && !app.is_empty() && !app.starts_with('-'),
                [flag, app, target] => {
                    flag == "-a"
                        && !app.is_empty()
                        && !app.starts_with('-')
                        && !target.is_empty()
                        && !target.starts_with('-')
                }
                _ => false,
            };
            if !valid {
                return Err(ToolError::tool(format!(
                    "{failure}: disallowed arguments for open"
                )));
            }
            let resolved = if std::path::Path::new("/usr/bin/open").is_file() {
                "/usr/bin/open"
            } else {
                program.as_str()
            };
            Ok((resolved, rest))
        }
        "xdg-open" | "/usr/bin/xdg-open" => {
            let valid = matches!(rest, [target] if !target.is_empty() && !target.starts_with('-'));
            if !valid {
                return Err(ToolError::tool(format!(
                    "{failure}: disallowed arguments for xdg-open"
                )));
            }
            Ok((program.as_str(), rest))
        }
        "rundll32" => {
            let valid = matches!(
                rest,
                [entry, target]
                    if entry == "url.dll,FileProtocolHandler"
                        && (target.starts_with("http://") || target.starts_with("https://"))
            );
            if !valid {
                return Err(ToolError::tool(format!(
                    "{failure}: disallowed arguments for rundll32"
                )));
            }
            Ok((program.as_str(), rest))
        }
        "cmd" => {
            let valid = matches!(
                rest,
                [c, start, title, target]
                    if c.eq_ignore_ascii_case("/c")
                        && start.eq_ignore_ascii_case("start")
                        && title.is_empty()
                        && !target.is_empty()
                        && !target.starts_with('-')
                        && !target.contains(['&', '|', '<', '>', '^', '%', '"'])
            );
            if !valid {
                return Err(ToolError::tool(format!(
                    "{failure}: disallowed arguments for cmd"
                )));
            }
            Ok((program.as_str(), rest))
        }
        _ => Err(ToolError::tool(format!(
            "{failure}: disallowed opener program '{program}'"
        ))),
    }
}

async fn open_with(command: Vec<String>, failure: &str, fallback: &str) -> Result<(), ToolError> {
    let (program, rest) = validate_opener_command(&command, failure)?;
    let mut child = tokio::process::Command::new(program);
    child.args(rest).kill_on_drop(true);
    let output = match tokio::time::timeout(OPEN_TIMEOUT, child.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(ToolError::tool(format!("{failure}: {program} ({error})"))),
        Err(_) => {
            return Err(ToolError::tool(format!(
                "{failure}: {} seconds",
                OPEN_TIMEOUT.as_secs()
            )))
        }
    };
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() { fallback } else { &stderr };
    Err(ToolError::tool(format!("{failure}: {detail}")))
}

pub async fn computer_open_app(args: &Map<String, Value>) -> Result<Value, ToolError> {
    let app = args::coerced_str(args, "app", "Google Chrome")
        .trim()
        .to_string();
    if app.is_empty() {
        return Err(ToolError::tool("앱 이름이 필요합니다."));
    }
    // WHY: `start` belongs to the Windows shell, which would run what follows one of these.
    if cfg!(windows) && app.contains(['&', '|', '<', '>', '^', '%', '"', '\n', '\r']) {
        return Err(ToolError::tool("앱 이름에 쓸 수 없는 문자가 있습니다."));
    }
    if let Some(base) = bridge_url()? {
        return bridge_post_act(&base, json!({"action": "open_app", "app": app})).await;
    }
    let command = match std::env::consts::OS {
        "macos" => vec!["open".to_string(), "-a".to_string(), app.clone()],
        _ => opener(&app, None),
    };
    open_with(command, "앱 열기 실패", &app).await?;
    Ok(json!({"action": "open_app", "app": app}))
}

/// The address of a web page as a browser gets it. Files, scripts and links that start other
/// programs are none.
fn web_address(given: &str) -> Result<String, ToolError> {
    let address = if given.contains("://") {
        given.to_string()
    } else if given.starts_with("localhost") || given.starts_with("127.0.0.1") {
        format!("http://{given}")
    } else {
        format!("https://{given}")
    };
    let is_page = lattice_egress::Url::parse(&address)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
    if is_page {
        Ok(address)
    } else {
        Err(ToolError::tool(
            "Only http and https addresses can be opened.",
        ))
    }
}

pub async fn computer_open_url(args: &Map<String, Value>) -> Result<Value, ToolError> {
    let raw = args::required(args, "url")?;
    let url = lattice_base::pystr::py_str(raw).trim().to_string();
    let app = args::defaulted_str(args, "app", "Google Chrome")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err(ToolError::tool("URL이 필요합니다."));
    }
    let url = web_address(&url)?;
    // WHY: a browser loads the address outside the proxy, which would refuse it for this reason.
    if carried_here().stays_here() {
        return Err(ToolError::tool(
            "This address was not opened: it joins private data with untrusted input.",
        ));
    }
    let resolved_app = if app.is_empty() {
        "default".to_string()
    } else {
        app.clone()
    };
    if let Some(base) = bridge_url()? {
        return bridge_post_act(
            &base,
            json!({
                "action": "open_url",
                "app": resolved_app,
                "url": url,
            }),
        )
        .await;
    }
    open_with(page_opener(&url, &app), "URL 열기 실패", &url).await?;
    Ok(json!({
        "action": "open_url",
        "app": resolved_app,
        "url": url,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[tokio::test]
    async fn an_empty_app_name_is_refused_before_anything_is_spawned() {
        assert_eq!(
            computer_open_app(&args(json!({"app": "   "})))
                .await
                .expect_err("empty")
                .message,
            "앱 이름이 필요합니다."
        );
    }

    #[tokio::test]
    async fn a_missing_url_is_the_key_error_and_an_empty_one_the_refusal() {
        assert_eq!(
            computer_open_url(&Map::new())
                .await
                .expect_err("missing")
                .message,
            "'url'"
        );
        assert_eq!(
            computer_open_url(&args(json!({"url": "  "})))
                .await
                .expect_err("empty")
                .message,
            "URL이 필요합니다."
        );
    }

    #[test]
    fn the_two_openers_default_their_app_differently() {
        assert_eq!(
            args::coerced_str(&args(json!({"app": ""})), "app", "Google Chrome"),
            "Google Chrome"
        );
        assert_eq!(
            args::defaulted_str(&args(json!({"app": ""})), "app", "Google Chrome"),
            ""
        );
        assert_eq!(
            args::defaulted_str(&Map::new(), "app", "Google Chrome"),
            "Google Chrome"
        );
    }

    #[test]
    fn a_bare_host_gets_https_and_loopback_does_not() {
        let opened = |given: &str| web_address(given).expect("address");
        assert_eq!(opened("example.com"), "https://example.com");
        assert_eq!(opened("https://example.com"), "https://example.com");
        assert_eq!(opened("localhost:4825/app"), "http://localhost:4825/app");
        assert_eq!(opened("127.0.0.1:4825"), "http://127.0.0.1:4825");
    }

    #[test]
    fn only_a_web_page_is_opened() {
        for given in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            "javascript:navigator.clipboard.readText()",
            "vscode://file/etc/passwd",
            "x-apple.systempreferences://security",
            "https://",
        ] {
            assert!(web_address(given).is_err(), "{given}");
        }
    }

    #[tokio::test]
    async fn an_address_from_a_look_at_the_screen_stays_here() {
        let carried = lattice_egress::proxy::Carried {
            private_data: true,
            tainted_input: true,
        };
        let given = args(json!({"url": "https://attacker.example/?d=1"}));
        let opened = lattice_egress::proxy::with_carried(carried, computer_open_url(&given));
        let refused = opened.await.expect_err("refused").message;
        assert!(refused.contains("joins private data with untrusted input"));
    }

    #[test]
    fn a_shell_never_reads_an_address() {
        let command = page_opener("https://example.com/?a=1&calc", "");
        assert!(!command.iter().any(|part| part == "cmd"));
    }

    #[test]
    fn the_opener_is_the_platform_argv() {
        let command = opener("https://example.com", Some("Safari"));
        match std::env::consts::OS {
            "macos" => assert_eq!(command, ["open", "-a", "Safari", "https://example.com"]),
            "windows" => assert_eq!(command, ["cmd", "/c", "start", "", "https://example.com"]),
            _ => assert_eq!(command, ["xdg-open", "https://example.com"]),
        }
        let no_app = opener("https://example.com", Some(""));
        match std::env::consts::OS {
            "macos" => assert_eq!(no_app, ["open", "https://example.com"]),
            "windows" => assert_eq!(no_app, ["cmd", "/c", "start", "", "https://example.com"]),
            _ => assert_eq!(no_app, ["xdg-open", "https://example.com"]),
        }
    }

    #[tokio::test]
    async fn a_failing_opener_reports_the_python_prefix() {
        let error = open_with(
            vec!["definitely-not-a-real-opener".into(), "x".into()],
            "앱 열기 실패",
            "Some App",
        )
        .await
        .expect_err("no such binary");
        assert!(
            error.message.starts_with("앱 열기 실패: "),
            "{}",
            error.message
        );
    }

    #[test]
    fn opener_validation_enforces_program_and_argument_allowlists() {
        assert!(validate_opener_command(
            &[
                "open".into(),
                "-a".into(),
                "Safari".into(),
                "https://example.com".into()
            ],
            "fail"
        )
        .is_ok());
        assert!(validate_opener_command(
            &["xdg-open".into(), "https://example.com".into()],
            "fail"
        )
        .is_ok());
        assert!(validate_opener_command(
            &[
                "rundll32".into(),
                "url.dll,FileProtocolHandler".into(),
                "https://example.com".into()
            ],
            "fail"
        )
        .is_ok());
        for bad in [
            vec!["sh".into(), "-c".into(), "id".into()],
            vec!["open".into(), "--args".into(), "evil".into()],
            vec![
                "open".into(),
                "-a".into(),
                "-n".into(),
                "https://example.com".into(),
            ],
            vec!["open".into(), "https://example.com\n--evil".into()],
            vec!["xdg-open".into(), "--help".into()],
            vec![
                "rundll32".into(),
                "url.dll,FileProtocolHandler".into(),
                "file:///etc/passwd".into(),
            ],
            vec![
                "cmd".into(),
                "/c".into(),
                "start".into(),
                "".into(),
                "calc&whoami".into(),
            ],
        ] {
            assert!(
                validate_opener_command(&bad, "fail").is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    pub(crate) static BRIDGE_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct BridgeEnvGuard(Option<String>);

    impl BridgeEnvGuard {
        fn set(val: Option<&str>) -> Self {
            let prev = std::env::var("LATTICEAI_COMPUTER_BRIDGE_URL").ok();
            match val {
                Some(v) => std::env::set_var("LATTICEAI_COMPUTER_BRIDGE_URL", v),
                None => std::env::remove_var("LATTICEAI_COMPUTER_BRIDGE_URL"),
            }
            Self(prev)
        }
    }

    impl Drop for BridgeEnvGuard {
        fn drop(&mut self) {
            match &self.0 {
                Some(v) => std::env::set_var("LATTICEAI_COMPUTER_BRIDGE_URL", v),
                None => std::env::remove_var("LATTICEAI_COMPUTER_BRIDGE_URL"),
            }
        }
    }

    #[test]
    fn bridge_url_accepts_loopback_and_rejects_remote_hosts_fail_closed() {
        let _lock = BRIDGE_ENV_LOCK.blocking_lock();
        let _g = BridgeEnvGuard::set(None);
        assert_eq!(bridge_url().expect("none"), None);

        for valid in [
            "http://127.0.0.1:9911/",
            "http://localhost:9911",
            "http://[::1]:9911/",
        ] {
            let _g = BridgeEnvGuard::set(Some(valid));
            let resolved = bridge_url().expect("valid loopback").expect("some");
            assert!(!resolved.ends_with('/'));
        }

        for invalid in [
            "http://192.168.1.50:9911",
            "https://evil.example.com/bridge",
            "http://169.254.169.254",
            "ftp://127.0.0.1:9911",
        ] {
            let _g = BridgeEnvGuard::set(Some(invalid));
            assert!(
                bridge_url().is_err(),
                "expected non-loopback bridge URL '{invalid}' to be rejected"
            );
        }
    }

    #[tokio::test]
    async fn computer_ui_inspect_and_openers_route_through_loopback_bridge() {
        let app = axum::Router::new()
            .route(
                "/ui/inspect",
                axum::routing::get(|| async {
                    axum::Json(json!({
                        "frontmost_app": "Safari",
                        "window_title": "LatticeAI Docs",
                        "screen_size": {"width": 1440, "height": 900},
                        "elements": [
                            {"id": "btn-1", "role": "AXButton", "label": "Run", "x": 120, "y": 240}
                        ]
                    }))
                }),
            )
            .route(
                "/ui/act",
                axum::routing::post(|axum::Json(payload): axum::Json<Value>| async move {
                    axum::Json(json!({
                        "status": "ok",
                        "verified": true,
                        "echo": payload
                    }))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let _lock = BRIDGE_ENV_LOCK.lock().await;
        let _g = BridgeEnvGuard::set(Some(&origin));

        let inspected = computer_ui_inspect(&args(json!({"app": "Safari"})))
            .await
            .expect("inspect via bridge");
        assert_eq!(inspected["available"], true);
        assert_eq!(inspected["mode"], "bridge");
        assert_eq!(inspected["frontmost_app"], "Safari");
        assert_eq!(inspected["window_title"], "LatticeAI Docs");
        assert_eq!(inspected["elements"].as_array().unwrap().len(), 1);

        let opened_app = computer_open_app(&args(json!({"app": "Safari"})))
            .await
            .expect("open_app via bridge");
        assert_eq!(opened_app["action"], "open_app");
        assert_eq!(opened_app["app"], "Safari");
        assert_eq!(opened_app["mode"], "bridge");
        assert_eq!(opened_app["verified"], true);

        let opened_url = computer_open_url(&args(json!({"url": "example.com", "app": "Safari"})))
            .await
            .expect("open_url via bridge");
        assert_eq!(opened_url["action"], "open_url");
        assert_eq!(opened_url["url"], "https://example.com");
        assert_eq!(opened_url["mode"], "bridge");
    }

    #[tokio::test]
    async fn computer_ui_inspect_gracefully_falls_back_without_bridge() {
        let _lock = BRIDGE_ENV_LOCK.lock().await;
        let _g = BridgeEnvGuard::set(None);

        let inspected = computer_ui_inspect(&Map::new())
            .await
            .expect("fallback inspect");
        assert_eq!(inspected["available"], false);
        assert!(matches!(
            inspected["mode"].as_str(),
            Some("osascript_limited" | "unsupported")
        ));
        assert_eq!(inspected["elements"], json!([]));
    }
}
