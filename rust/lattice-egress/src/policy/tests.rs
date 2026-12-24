use super::*;

fn judge(
    purpose: HttpPurpose,
    method: &Method,
    url: &str,
    body_bytes: Option<u64>,
    configured: &[&str],
    local_only: bool,
) -> Result<(), Refusal> {
    let url = Url::parse(url).expect("url");
    let configured: Vec<String> = configured
        .iter()
        .map(|raw| origin(&Url::parse(raw).expect("origin")))
        .collect();
    check(
        Outgoing {
            purpose,
            method,
            url: &url,
            body_bytes,
        },
        &configured,
        local_only,
    )
    .map_err(|denied| denied.refusal)
}

#[test]
fn a_host_is_judged_by_its_address_or_its_name() {
    for host in [
        "127.0.0.1",
        "127.9.9.9",
        "[::1]",
        "localhost",
        "app.localhost",
        "LOCALHOST.",
        "::ffff:127.0.0.1",
    ] {
        assert_eq!(Reach::of_host(host), Reach::Loopback, "{host}");
    }
    for host in [
        "10.0.0.4",
        "192.168.1.9",
        "100.101.1.2",
        "fd00::1",
        "169.254.169.254",
        "gpu-box",
        "nas.local",
        "host.docker.internal",
    ] {
        assert_eq!(Reach::of_host(host), Reach::LocalNetwork, "{host}");
    }
    for host in [
        "8.8.8.8",
        "api.openai.com",
        "localhost.evil.example",
        "127.0.0.1.nip.io",
        "100.200.1.1",
        "",
    ] {
        assert_eq!(Reach::of_host(host), Reach::Internet, "{host}");
    }
}

#[test]
fn a_model_provider_reaches_only_the_origin_it_was_given() {
    let cloud = "https://api.example.com/v1";
    let send = |url, configured: &[&str]| {
        judge(
            HttpPurpose::ModelProvider,
            &Method::POST,
            url,
            Some(10),
            configured,
            false,
        )
    };
    assert_eq!(send(cloud, &[cloud]), Ok(()));
    assert_eq!(send("http://127.0.0.1:11434/v1", &[]), Ok(()));
    assert_eq!(
        send("http://gpu-box:11434/v1", &["http://gpu-box:11434"]),
        Ok(())
    );
    assert_eq!(send(cloud, &[]), Err(Refusal::Host));
    for other in [
        "https://api.example.com:8443/v1",
        "http://api.example.com/v1",
        "https://api.example.com.evil.example/v1",
    ] {
        assert_eq!(send(other, &[cloud]), Err(Refusal::Host), "{other}");
    }
    let plain = "http://api.example.com/v1";
    assert_eq!(send(plain, &[plain]), Err(Refusal::PlainText));
}

#[test]
fn local_only_refuses_every_other_machine_for_every_purpose() {
    for purpose in HttpPurpose::ALL {
        for url in [
            "https://api.example.com/",
            "http://192.168.0.7/",
            "http://gpu-box/",
        ] {
            assert_eq!(
                judge(purpose, &Method::GET, url, Some(0), &[url], true),
                Err(Refusal::LocalOnly),
                "{purpose:?} {url}"
            );
        }
        assert_eq!(
            judge(
                purpose,
                &Method::GET,
                "http://127.0.0.1:9/",
                Some(0),
                &[],
                true
            ),
            Ok(()),
            "{purpose:?}"
        );
    }
}

#[test]
fn a_reading_purpose_sends_nothing() {
    for purpose in [HttpPurpose::WebFetch, HttpPurpose::ModelDownload] {
        let url = "https://example.com/page";
        assert_eq!(
            judge(purpose, &Method::GET, url, Some(0), &[], false),
            Ok(())
        );
        assert_eq!(
            judge(purpose, &Method::POST, url, Some(0), &[], false),
            Err(Refusal::Method)
        );
        assert_eq!(
            judge(purpose, &Method::GET, url, Some(1), &[], false),
            Err(Refusal::BodySize)
        );
        assert_eq!(
            judge(purpose, &Method::GET, url, None, &[], false),
            Err(Refusal::UnknownBodySize)
        );
    }
    let plain = "http://example.com/model.gguf";
    assert_eq!(
        judge(
            HttpPurpose::ModelDownload,
            &Method::GET,
            plain,
            Some(0),
            &[],
            false
        ),
        Err(Refusal::PlainText)
    );
}

#[test]
fn a_body_has_a_ceiling_and_a_stream_stays_on_this_machine() {
    let cloud = "https://api.example.com/";
    let over = Rule::of(HttpPurpose::ModelProvider).max_body + 1;
    let send = |url, bytes| {
        judge(
            HttpPurpose::ModelProvider,
            &Method::POST,
            url,
            bytes,
            &[cloud],
            false,
        )
    };
    assert_eq!(send(cloud, Some(over - 1)), Ok(()));
    assert_eq!(send(cloud, Some(over)), Err(Refusal::BodySize));
    assert_eq!(send(cloud, None), Err(Refusal::UnknownBodySize));
    assert_eq!(send("http://127.0.0.1:8080/", None), Ok(()));
}

#[test]
fn a_bridge_never_leaves_the_machine_and_a_worker_only_goes_where_it_was_put() {
    let url = "http://192.168.0.7:4825/";
    let send = |purpose, configured: &[&str]| {
        judge(purpose, &Method::POST, url, Some(1), configured, false)
    };
    assert_eq!(send(HttpPurpose::LocalBridge, &[url]), Err(Refusal::Host));
    assert_eq!(send(HttpPurpose::LocalWorker, &[]), Err(Refusal::Host));
    assert_eq!(send(HttpPurpose::LocalWorker, &[url]), Ok(()));
}

#[test]
fn a_redirect_cannot_carry_content_to_another_origin() {
    let url = |raw: &str| Url::parse(raw).expect("url");
    let from = url("https://api.example.com/v1");
    let follow = |purpose, to: &str| may_follow(purpose, &from, &url(to), false);
    assert!(follow(
        HttpPurpose::ModelProvider,
        "https://api.example.com/v2"
    ));
    assert!(!follow(
        HttpPurpose::ModelProvider,
        "https://evil.example/v1"
    ));
    assert!(!follow(
        HttpPurpose::ModelProvider,
        "http://api.example.com/v1"
    ));
    assert!(!follow(HttpPurpose::LocalWorker, "https://evil.example/"));
    assert!(follow(
        HttpPurpose::ModelDownload,
        "https://cdn.example.net/file"
    ));
    assert!(!follow(
        HttpPurpose::ModelDownload,
        "http://cdn.example.net/file"
    ));
    assert!(!may_follow(
        HttpPurpose::ModelDownload,
        &from,
        &url("https://cdn.example.net/file"),
        true
    ));
}
