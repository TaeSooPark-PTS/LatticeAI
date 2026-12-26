//! Streams of packs through the application: sign-in, address and content.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::Router;
use lattice_host::gateway::packs::models::PackModels;
use lattice_host::gateway::packs::sign_ins::{Kind, NewSignIn, SignIn, SignIns};
use lattice_host::gateway::packs::streams::Streams;
use lattice_host::gateway::packs::AppServices;
use lattice_packs::services::{Caller, Services};
use lattice_plugin_api::types::{ErrorCode, StreamId, StreamProtocol, StreamRequest};
use lattice_retrieval::search_api::RetrievalApiState;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

use super::product_controls;

const OWNER: &str = "owner@lattice.test";
const WAIT_MS: u32 = 5_000;

struct Desk {
    runtime: Runtime,
    services: AppServices,
    _folder: tempfile::TempDir,
}

fn owner() -> Caller {
    Caller {
        user: OWNER.into(),
        workspace: "personal".into(),
    }
}

impl Desk {
    fn new() -> Self {
        let runtime = Runtime::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let entered = runtime.enter();
        let (state, _) = product_controls::product(folder.path(), &[OWNER]);
        drop(entered);
        let retrieval = RetrievalApiState::new(
            Arc::clone(&state.auth),
            Some(Arc::clone(&state.store)),
            state.config.clone(),
        );
        let services = AppServices {
            runtime: Some(runtime.handle().clone()),
            store: Arc::clone(&state.store),
            retrieval: Arc::new(retrieval),
            models: Arc::clone(&state.native_runtime.models),
            governance: state.governance.clone(),
            blobs: folder.path().into(),
            sign_ins: Arc::new(SignIns::open(folder.path())),
            streams: Streams::default(),
            inference: PackModels::installed(folder.path()),
        };
        Self {
            runtime,
            services,
            _folder: folder,
        }
    }

    fn listen(&self) -> (TcpListener, String) {
        let listener = self
            .runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let address = listener.local_addr().unwrap().to_string();
        (listener, address)
    }

    fn keep(&self, kind: Kind, address: &str, secret: &str) {
        let new = NewSignIn {
            sign_in: SignIn {
                name: "mine".into(),
                kind,
                addresses: vec![address.into()],
            },
            secret: secret.into(),
        };
        self.services.sign_ins.put(&owner(), "pack", new).unwrap();
    }

    fn open(
        &self,
        protocol: StreamProtocol,
        address: &str,
        sign_in: Option<&str>,
    ) -> Result<StreamId, ErrorCode> {
        let request = StreamRequest {
            protocol,
            address: address.into(),
            headers: Vec::new(),
            credential: sign_in.map(str::to_owned),
        };
        let opened = self.services.stream_open(&owner(), "pack", &request);
        opened.map_err(|error| error.code)
    }

    fn read(&self, stream: StreamId, length: u32) -> String {
        let bytes = self.services.stream_read(stream, length, WAIT_MS).unwrap();
        String::from_utf8(bytes).unwrap()
    }
}

#[test]
fn a_web_socket_gets_its_key_and_keeps_messages_apart() {
    let desk = Desk::new();
    let (listener, address) = desk.listen();
    let live = |headers: HeaderMap, upgrade: WebSocketUpgrade| async move {
        assert_eq!(headers["x-api-key"], "key-123456");
        upgrade.on_upgrade(|mut socket| async move {
            while let Some(Ok(message)) = socket.recv().await {
                if let Message::Text(text) = &message {
                    let answer = format!("heard {text}");
                    socket.send(Message::text(answer)).await.unwrap();
                }
            }
        })
    };
    let app = Router::new().route("/live", get(live));
    desk.runtime
        .spawn(async move { axum::serve(listener, app).await });
    let url = format!("ws://{address}/live");
    desk.keep(
        Kind::Key {
            header: "x-api-key".into(),
        },
        &url,
        "key-123456",
    );
    let stream = desk
        .open(StreamProtocol::WebSocket, &url, Some("mine"))
        .unwrap();
    desk.services.stream_write(stream, b"one").unwrap();
    assert_eq!(desk.read(stream, 5), "heard");
    assert_eq!(desk.read(stream, 100), " one");
    assert!(desk
        .services
        .stream_read(stream, 100, 20)
        .unwrap()
        .is_empty());
    desk.services.stream_close(stream).unwrap();
    let gone = desk.services.stream_write(stream, b"two").unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
}

#[test]
fn a_mail_server_is_signed_in_to_before_the_pack_speaks() {
    let desk = Desk::new();
    let (listener, address) = desk.listen();
    desk.runtime.spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (from, mut to) = stream.into_split();
        let mut lines = BufReader::new(from).lines();
        to.write_all(b"* OK here\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            let tag = line.split(' ').next().unwrap_or_default();
            let answer = match line.as_str() {
                "L2 LOGIN \"me\" \"open sesame\"" => "OK in",
                "L1 CAPABILITY" | "A1 NOOP" => "OK done",
                _ => "NO",
            };
            to.write_all(format!("{tag} {answer}\r\n").as_bytes())
                .await
                .unwrap();
        }
    });
    desk.keep(
        Kind::Password { user: "me".into() },
        &address,
        "open sesame",
    );
    let stream = desk
        .open(StreamProtocol::Imap, &address, Some("mine"))
        .unwrap();
    desk.services.stream_write(stream, b"A1 NOOP\r\n").unwrap();
    assert_eq!(desk.read(stream, 100), "A1 OK done\r\n");
    let leaked = desk.services.stream_write(stream, b"A2 open sesame\r\n");
    assert_eq!(leaked.unwrap_err().code, ErrorCode::Denied);
    desk.services.stream_close(stream).unwrap();
}

#[test]
fn a_sign_in_never_goes_to_another_address_or_protocol() {
    let desk = Desk::new();
    let (listener, address) = desk.listen();
    let (other, elsewhere) = desk.listen();
    desk.keep(
        Kind::Password { user: "me".into() },
        &address,
        "open sesame",
    );
    for (protocol, address, name, code) in [
        (
            StreamProtocol::Imap,
            elsewhere.clone(),
            "mine",
            ErrorCode::Denied,
        ),
        (
            StreamProtocol::Imap,
            address.clone(),
            "other",
            ErrorCode::NotFound,
        ),
        (
            StreamProtocol::WebSocket,
            format!("ws://{address}"),
            "mine",
            ErrorCode::Denied,
        ),
        (
            StreamProtocol::WebSocket,
            address,
            "mine",
            ErrorCode::InvalidInput,
        ),
    ] {
        assert_eq!(desk.open(protocol, &address, Some(name)), Err(code));
    }
    desk.runtime.block_on(async {
        for listener in [listener, other] {
            let limit = std::time::Duration::from_millis(30);
            assert!(tokio::time::timeout(limit, listener.accept())
                .await
                .is_err());
        }
    });
}
