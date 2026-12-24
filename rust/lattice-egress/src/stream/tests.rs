use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{RootCertStore, ServerConfig};
use tokio_rustls::TlsAcceptor;

use super::*;

fn owner() -> SignIn {
    SignIn {
        user: "me@example.com".into(),
        password: "open sesame".into(),
    }
}

async fn heard(stream: &mut (impl Duplex + ?Sized), length: usize) -> String {
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).await.expect("read");
    String::from_utf8(bytes).expect("text")
}

/// A server that says what is due when it hears what it expects.
fn server(mut stream: DuplexStream, script: Vec<(&'static str, &'static str)>) {
    tokio::spawn(async move {
        for (expected, answer) in script {
            assert_eq!(heard(&mut stream, expected.len()).await, expected);
            stream.write_all(answer.as_bytes()).await.expect("write");
        }
    });
}

async fn begun(
    spoken: StreamProtocol,
    sign_in: Option<SignIn>,
    script: Vec<(&'static str, &'static str)>,
) -> (Result<(), Fault>, DuplexStream) {
    let (mut near, far) = duplex(4096);
    server(far, script);
    let result = sign_in::begin(&mut near, spoken, sign_in.as_ref(), true).await;
    (result, near)
}

#[test]
fn only_nearby_addresses_are_plain() {
    use StreamProtocol::{Imap, Mqtt, Smtp, Tls};
    for (protocol, address, expected) in [
        (
            Imap,
            "imap.example.com:993",
            "https://imap.example.com:993/",
        ),
        (Imap, "127.0.0.1:1143", "http://127.0.0.1:1143/"),
        (Tls, "127.0.0.1:1143", "https://127.0.0.1:1143/"),
        (Smtp, "192.168.0.4:587", "https://192.168.0.4:587/"),
        (Mqtt, "192.168.0.4:1883", "http://192.168.0.4:1883/"),
        (Mqtt, "192.168.0.4:8883", "https://192.168.0.4:8883/"),
        (
            Mqtt,
            "broker.example.com:1883",
            "https://broker.example.com:1883/",
        ),
    ] {
        let url = protocol.url(address).map(String::from);
        assert_eq!(url.as_deref(), Some(expected), "{address}");
    }
    for address in [
        "a@b.example:1",
        "b.example:1/x",
        "b.example:1/",
        "b.example:1?q",
        "",
    ] {
        assert_eq!(Imap.url(address), None, "{address}");
    }
}

#[tokio::test]
async fn a_password_never_goes_out_in_plain_text_to_another_machine() {
    let url = Url::parse("http://192.168.0.4:1883").expect("url");
    let refused = open(&url, StreamProtocol::Mqtt, Some(owner())).await;
    assert_eq!(refused.err().map(|f| f.kind()), Some(FaultKind::Credential));
}

#[tokio::test]
async fn imap_signs_in_with_what_the_server_offers() {
    let (result, _near) = begun(
        StreamProtocol::Imap,
        Some(owner()),
        vec![
            ("", "* OK ready\r\n"),
            (
                "L1 CAPABILITY\r\n",
                "* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\nL1 OK\r\n",
            ),
            ("L2 AUTHENTICATE PLAIN\r\n", "+ \r\n"),
            ("AG1lQGV4YW1wbGUuY29tAG9wZW4gc2VzYW1l\r\n", "L2 OK\r\n"),
        ],
    )
    .await;
    assert_eq!(result, Ok(()));
    let quoted = SignIn {
        password: "a\"b\\c secret".into(),
        ..owner()
    };
    let (result, mut near) = begun(
        StreamProtocol::Imap,
        Some(quoted),
        vec![
            ("", "* OK ready\r\n"),
            ("L1 CAPABILITY\r\n", "* CAPABILITY IMAP4rev1\r\nL1 OK\r\n"),
            (
                "L2 LOGIN \"me@example.com\" \"a\\\"b\\\\c secret\"\r\n",
                "* 3 EXISTS\r\nL2 OK\r\n* BYE\r\n",
            ),
        ],
    )
    .await;
    assert_eq!(result, Ok(()));
    assert_eq!(heard(&mut near, 7).await, "* BYE\r\n");
    let (refused, _near) = begun(
        StreamProtocol::Imap,
        Some(owner()),
        vec![
            ("", "* OK ready\r\n"),
            ("L1 CAPABILITY\r\n", "L1 OK\r\n"),
            (
                "L2 LOGIN \"me@example.com\" \"open sesame\"\r\n",
                "L2 NO open sesame\r\n",
            ),
        ],
    )
    .await;
    let fault = refused.expect_err("refused");
    assert_eq!(fault.kind(), FaultKind::Credential);
    assert!(!fault.to_string().contains("sesame"));
}

#[tokio::test]
async fn smtp_signs_in_after_the_greeting() {
    let hello = "EHLO [127.0.0.1]\r\n";
    for (offer, script) in [
        (
            "250-here\r\n250 AUTH PLAIN LOGIN\r\n",
            vec![(
                "AUTH PLAIN AG1lQGV4YW1wbGUuY29tAG9wZW4gc2VzYW1l\r\n",
                "235 yes\r\n",
            )],
        ),
        (
            "250-here\r\n250 AUTH LOGIN\r\n",
            vec![
                ("AUTH LOGIN\r\n", "334 VXNlcg\r\n"),
                ("bWVAZXhhbXBsZS5jb20=\r\n", "334 UGFzcw\r\n"),
                ("b3BlbiBzZXNhbWU=\r\n", "235 yes\r\n"),
            ],
        ),
    ] {
        let mut lines = vec![("", "220 here\r\n"), (hello, offer)];
        lines.extend(script);
        let (result, _near) = begun(StreamProtocol::Smtp, Some(owner()), lines).await;
        assert_eq!(result, Ok(()));
    }
    let bare = vec![("", "220 here\r\n"), (hello, "250 here\r\n")];
    let (open, _near) = begun(StreamProtocol::Smtp, None, bare.clone()).await;
    assert_eq!(open, Ok(()));
    let (refused, _near) = begun(StreamProtocol::Smtp, Some(owner()), bare).await;
    assert_eq!(refused.map_err(|f| f.kind()), Err(FaultKind::Credential));
}

/// A certificate for `localhost` and a client that trusts it.
fn trusted() -> (TlsAcceptor, Arc<ClientConfig>) {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("certificate");
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .expect("server");
    let mut roots = RootCertStore::empty();
    roots.add(made.cert.der().clone()).expect("root");
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    (TlsAcceptor::from(Arc::new(server)), Arc::new(client))
}

#[tokio::test]
async fn an_upgrade_encrypts_before_the_sign_in_and_checks_the_name() {
    for (host, injected) in [
        ("localhost", ""),
        ("localhost", "250 AUTH\r\n"),
        ("other", ""),
    ] {
        let (acceptor, config) = trusted();
        let (mut near, mut far) = duplex(16 * 1024);
        tokio::spawn(async move {
            far.write_all(b"220 here\r\n").await.expect("write");
            assert_eq!(heard(&mut far, 18).await, "EHLO [127.0.0.1]\r\n");
            far.write_all(b"250 STARTTLS\r\n").await.expect("write");
            assert_eq!(heard(&mut far, 10).await, "STARTTLS\r\n");
            let answer = format!("220 go\r\n{injected}");
            far.write_all(answer.as_bytes()).await.expect("write");
            if let Ok(mut stream) = acceptor.accept(far).await {
                assert_eq!(heard(&mut stream, 18).await, "EHLO [127.0.0.1]\r\n");
                stream
                    .write_all(b"250 AUTH PLAIN\r\n")
                    .await
                    .expect("write");
                assert!(heard(&mut stream, 11).await.starts_with("AUTH PLAIN "));
                stream.write_all(b"235 yes\r\n").await.expect("write");
                stream.flush().await.expect("flush");
            }
        });
        sign_in::start_tls(&mut near, StreamProtocol::Smtp)
            .await
            .expect("offered");
        let url = Url::parse(&format!("https://{host}:587")).expect("url");
        let secured = secure(near, &url, config).await;
        if host != "localhost" || !injected.is_empty() {
            assert!(secured.is_err(), "{host} {injected}");
            continue;
        }
        let mut stream = secured.expect("encrypted");
        let begun = sign_in::begin(&mut stream, StreamProtocol::Smtp, Some(&owner()), false).await;
        assert_eq!(begun, Ok(()));
    }
}

#[tokio::test]
async fn the_first_packet_of_a_broker_gets_the_sign_in() {
    let packet = b"\x10\x0f\0\x04MQTT\x04\x02\0\x1e\0\x03abc\xc0\0";
    let expected =
        b"\x10\x2c\0\x04MQTT\x04\xc2\0\x1e\0\x03abc\0\x0eme@example.com\0\x0bopen sesame\xc0\0";
    for cut in [1, 2, 9, packet.len() - 2, packet.len()] {
        let (near, mut far) = duplex(4096);
        let mut stream = mqtt::Joining::new(near, owner());
        for part in [&packet[..cut], &packet[cut..]] {
            stream.write_all(part).await.expect("write");
            stream.flush().await.expect("flush");
        }
        stream.write_all(b"later").await.expect("write");
        let mut got = vec![0; expected.len() + 5];
        far.read_exact(&mut got).await.expect("read");
        assert_eq!(got, [&expected[..], b"later"].concat(), "{cut}");
    }
    for wrong in [
        &b"\x30\x02ab"[..],
        b"\x10\x0f\0\x04MQTT\x05\x02\0\x1e\0\x03abc",
        b"\x10\x0f\0\x04MQTT\x04\xc2\0\x1e\0\x03abc",
        b"\x10\xff\xff\xff\xff\x01",
    ] {
        let (near, _far) = duplex(4096);
        let mut stream = mqtt::Joining::new(near, owner());
        assert!(stream.write_all(wrong).await.is_err(), "{wrong:?}");
    }
}
