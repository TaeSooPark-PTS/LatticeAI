use reqwest::header::{HeaderValue, AUTHORIZATION, CONTENT_ENCODING, COOKIE, USER_AGENT};
use reqwest::Method;

use super::*;
use crate::credentials::Credential;

const HOME: &str = "https://api.example.com/v1";
const KEPT: &str = "kept-value-0001";

fn pattern() -> String {
    format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2")
}

fn vault() -> Vault {
    let vault = Vault::default();
    vault.put(Credential::bearer("cloud", HOME, KEPT).expect("credential"));
    vault
}

fn asking(url: &str) -> Request {
    Request::new(Method::POST, Url::parse(url).expect("address"))
}

fn judged(request: &mut Request, purpose: HttpPurpose) -> Result<usize, Refusal> {
    inspect(request, purpose, Source::Caller, &vault())
}

fn sending(content: impl Into<reqwest::Body>) -> Request {
    let mut request = asking(HOME);
    *request.body_mut() = Some(content.into());
    request
}

fn sent(request: &Request) -> String {
    let body = request.body().and_then(reqwest::Body::as_bytes);
    String::from_utf8_lossy(body.expect("content")).into_owned()
}

#[test]
fn ordinary_content_is_left_as_it_is() {
    let content = r#"{ "max_tokens": 5, "messages": ["the token count is 12"] }"#;
    let mut request = sending(content);
    assert_eq!(judged(&mut request, HttpPurpose::ModelProvider), Ok(0));
    assert_eq!(sent(&request), content);
}

#[test]
fn secrets_are_taken_out_of_content_for_a_model() {
    let nested = serde_json::json!({ "password": "correct-horse", "note": "fine" }).to_string();
    let content = serde_json::json!({
        "messages": [{ "content": format!("use {} now", pattern()) }],
        "known": format!("before {KEPT} after"),
        "api_key": "short-but-named",
        "arguments": nested,
    });
    let mut request = sending(content.to_string());
    let count = judged(&mut request, HttpPurpose::ModelProvider).expect("allowed");
    assert_eq!(count, 4);
    let sent = sent(&request);
    for secret in [&pattern(), KEPT, "short-but-named", "correct-horse"] {
        assert!(!sent.contains(secret), "{secret}");
    }
    assert!(sent.contains("fine") && sent.contains("now"));
}

#[test]
fn a_secret_that_hides_behind_a_second_field_is_not_sent() {
    let content = format!(r#"{{"note":"{KEPT}","note":"clean"}}"#);
    let mut request = sending(content);
    assert_eq!(judged(&mut request, HttpPurpose::McpServer), Ok(0));
    assert_eq!(sent(&request), r#"{"note":"clean"}"#);
}

#[test]
fn other_purposes_and_other_formats_are_refused_with_a_secret() {
    let json = serde_json::json!({ "note": pattern() }).to_string();
    let escaped = r#"{"note":"kept-valu\u0065-0001"}"#;
    let wide: Vec<u8> = KEPT.bytes().flat_map(|byte| [byte, 0]).collect();
    let refused = [
        (HttpPurpose::McpServer, json.into_bytes()),
        (HttpPurpose::McpServer, escaped.as_bytes().to_vec()),
        (HttpPurpose::ModelProvider, pattern().into_bytes()),
        (HttpPurpose::ModelProvider, wide),
        (
            HttpPurpose::ModelProvider,
            b"a=kept%2Dvalue%2D0001".to_vec(),
        ),
    ];
    for (purpose, content) in refused {
        let label = String::from_utf8_lossy(&content).into_owned();
        let mut request = sending(content);
        assert_eq!(
            judged(&mut request, purpose),
            Err(Refusal::Secret),
            "{label}"
        );
    }
}

#[test]
fn content_that_cannot_be_read_is_refused() {
    let mut packed = sending("{}");
    packed
        .headers_mut()
        .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    assert_eq!(
        judged(&mut packed, HttpPurpose::ModelProvider),
        Err(Refusal::Unscannable)
    );
    let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>("x")]);
    let mut streamed = sending(reqwest::Body::wrap_stream(chunks));
    assert_eq!(
        judged(&mut streamed, HttpPurpose::ModelProvider),
        Err(Refusal::Unscannable)
    );
}

#[test]
fn content_for_a_service_on_the_own_network_is_not_searched() {
    let mut own = asking("http://192.168.0.7:8080/");
    *own.body_mut() = Some(pattern().into());
    assert_eq!(judged(&mut own, HttpPurpose::LocalService), Ok(0));
    let mut away = sending(pattern());
    assert_eq!(
        judged(&mut away, HttpPurpose::LocalService),
        Err(Refusal::Secret)
    );
}

#[test]
fn an_address_with_a_secret_is_refused() {
    let key = pattern();
    let refused = [
        (HttpPurpose::WebFetch, format!("https://a.example/{key}")),
        (
            HttpPurpose::WebFetch,
            format!("https://a.example/?q={KEPT}"),
        ),
        (
            HttpPurpose::WebFetch,
            "https://a.example/?q=kept%252Dvalue%252D0001".to_owned(),
        ),
        (
            HttpPurpose::WebFetch,
            "https://a.example/?access_token=opaque-value".to_owned(),
        ),
        (
            HttpPurpose::WebFetch,
            "https://me:pass@a.example/".to_owned(),
        ),
        (
            HttpPurpose::ModelProvider,
            format!("https://a.example/?key={KEPT}"),
        ),
    ];
    for (purpose, url) in refused {
        assert_eq!(
            judged(&mut asking(&url), purpose),
            Err(Refusal::Secret),
            "{url}"
        );
    }
    let own = format!("{HOME}?key={KEPT}");
    assert_eq!(judged(&mut asking(&own), HttpPurpose::ModelProvider), Ok(0));
    let plain = "https://a.example/?q=token+count&next_token=12";
    assert_eq!(judged(&mut asking(plain), HttpPurpose::WebFetch), Ok(0));
}

#[test]
fn a_server_may_put_its_own_key_in_a_redirect_but_not_the_users() {
    let judge = |url: &str| {
        inspect(
            &mut asking(url),
            HttpPurpose::ModelDownload,
            Source::Server,
            &vault(),
        )
    };
    assert_eq!(
        judge("https://cdn.example/f?token=its-own-signature"),
        Ok(0)
    );
    assert_eq!(
        judge(&format!("https://cdn.example/f?token={KEPT}")),
        Err(Refusal::Secret)
    );
}

#[test]
fn a_header_carries_a_secret_only_where_one_is_expected() {
    let with = |name, value: String| {
        let mut request = asking(HOME);
        request
            .headers_mut()
            .insert(name, HeaderValue::from_str(&value).expect("value"));
        request
    };
    let bearer = format!("Bearer {}", pattern());
    let allowed = [HttpPurpose::ModelProvider, HttpPurpose::ModelDownload];
    for purpose in allowed {
        assert_eq!(
            judged(&mut with(AUTHORIZATION, bearer.clone()), purpose),
            Ok(0)
        );
    }
    let refused = [
        (HttpPurpose::WebFetch, AUTHORIZATION, bearer.clone()),
        (HttpPurpose::WebFetch, COOKIE, "a=b".to_owned()),
        (HttpPurpose::ModelProvider, USER_AGENT, bearer),
    ];
    for (purpose, name, value) in refused {
        assert_eq!(
            judged(&mut with(name, value), purpose),
            Err(Refusal::Secret)
        );
    }
    let mut elsewhere = with(AUTHORIZATION, format!("Bearer {KEPT}"));
    *elsewhere.url_mut() = Url::parse("https://other.example/").expect("address");
    assert_eq!(
        judged(&mut elsewhere, HttpPurpose::ModelProvider),
        Err(Refusal::Secret)
    );
}
