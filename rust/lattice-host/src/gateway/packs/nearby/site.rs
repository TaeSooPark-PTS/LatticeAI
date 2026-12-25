//! What other devices see: the page of one pack, its boxes and its rooms, over TLS.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path as Parameter, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::serve::Listener;
use axum::Router;
use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use lattice_packs::packs::Packs;
use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch, Semaphore};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

use super::boxes::{Boxes, MOST_ITEM_BYTES};

const MOST_HANDSHAKES: usize = 32;
const HANDSHAKE: Duration = Duration::from_secs(10);
const MOST_MEMBERS: usize = 8;
const MOST_FRAME: usize = 64 * 1024;
const WAITING_FRAMES: usize = 256;
const PING: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(60);

/// Where the other devices come in.
#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub address: Ipv4Addr,
    pub port: u16,
}

impl Place {
    /// The address with a name, which sign-ins on the other device need.
    pub fn origin(&self) -> String {
        format!("https://{}:{}", self.name, self.port)
    }

    pub fn numeric(&self) -> String {
        format!("https://{}:{}", self.address, self.port)
    }

    fn is(&self, host: &str) -> bool {
        host == format!("{}:{}", self.name, self.port)
            || host == format!("{}:{}", self.address, self.port)
    }
}

type Frame = (u64, Bytes);

#[derive(Default)]
struct Rooms {
    open: Mutex<HashMap<String, broadcast::Sender<Frame>>>,
}

impl Rooms {
    fn all(&self) -> MutexGuard<'_, HashMap<String, broadcast::Sender<Frame>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn join(&self, id: &str) -> Option<(broadcast::Sender<Frame>, broadcast::Receiver<Frame>)> {
        let mut open = self.all();
        open.retain(|_, room| room.receiver_count() > 0);
        let room = open
            .entry(id.to_owned())
            .or_insert_with(|| broadcast::channel(WAITING_FRAMES).0);
        (room.receiver_count() < MOST_MEMBERS).then(|| (room.clone(), room.subscribe()))
    }
}

/// Everything that one switched-on page needs.
pub struct Site {
    pub pack: String,
    pub place: Place,
    pub packs: Arc<Packs>,
    pub boxes: Arc<Boxes>,
    pub authority: Vec<u8>,
    pub ended: watch::Receiver<bool>,
    rooms: Rooms,
    members: std::sync::atomic::AtomicU64,
}

impl Site {
    pub fn new(
        pack: String,
        place: Place,
        packs: Arc<Packs>,
        boxes: Arc<Boxes>,
        authority: Vec<u8>,
        ended: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            pack,
            place,
            packs,
            boxes,
            authority,
            ended,
            rooms: Rooms::default(),
            members: std::sync::atomic::AtomicU64::default(),
        })
    }

    /// Every pack has a folder of its own, so that what a browser keeps for one never serves another.
    fn path(&self) -> String {
        format!("/page/{}/index.html", self.pack)
    }

    fn own_box(&self, id: &str) -> PackResult<()> {
        self.packs.nearby_page(&self.pack)?;
        if self.boxes.belongs(id, &self.pack) {
            Ok(())
        } else {
            Err(PackError::new(ErrorCode::NotFound, "no such box"))
        }
    }
}

/// Finishes handshakes beside each other, so that a slow device keeps nobody waiting.
struct Door {
    ready: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    own: SocketAddr,
}

impl Door {
    fn open(listener: TcpListener, config: Arc<ServerConfig>) -> std::io::Result<Self> {
        let own = listener.local_addr()?;
        let (send, ready) = mpsc::channel(MOST_HANDSHAKES);
        let acceptor = TlsAcceptor::from(config);
        let waiting = Arc::new(Semaphore::new(MOST_HANDSHAKES));
        tasks::spawn_service("nearby-door", WorkClass::Maintenance, async move {
            loop {
                let Ok(permit) = Arc::clone(&waiting).acquire_owned().await else {
                    return;
                };
                let (stream, from) = tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => {
                            tracing::debug!("a nearby device did not get in: {error}");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    },
                    () = send.closed() => return,
                };
                let (acceptor, send) = (acceptor.clone(), send.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    let secured = tokio::time::timeout(HANDSHAKE, acceptor.accept(stream)).await;
                    if let Ok(Ok(stream)) = secured {
                        drop(send.send((stream, from)).await);
                    }
                });
            }
        });
        Ok(Self { ready, own })
    }
}

impl Listener for Door {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(accepted) => accepted,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.own)
    }
}

/// Waits until the page is switched off.
async fn off(mut ended: watch::Receiver<bool>) {
    drop(ended.wait_for(|ended| *ended).await);
}

/// Serves the site until it is switched off.
pub async fn serve(listener: TcpListener, config: Arc<ServerConfig>, site: Arc<Site>) {
    let over = off(site.ended.clone());
    let door = match Door::open(listener, config) {
        Ok(door) => door,
        Err(error) => return tracing::warn!("the nearby address did not open: {error}"),
    };
    let service = router(site);
    if let Err(error) = axum::serve(door, service)
        .with_graceful_shutdown(over)
        .await
    {
        tracing::warn!("the nearby address ended: {error}");
    }
}

fn router(site: Arc<Site>) -> Router {
    Router::new()
        .route(
            "/",
            get(|State(site): State<Arc<Site>>| async move { Redirect::temporary(&site.path()) }),
        )
        .route("/authority.crt", get(authority))
        .route("/page/{pack}/{*path}", get(file))
        .route("/box/{id}", get(shared).post(put))
        .route("/room/{id}", get(room))
        .layer(DefaultBodyLimit::max(MOST_ITEM_BYTES))
        .with_state(Arc::clone(&site))
        .layer(from_fn_with_state(site, guard))
}

fn refusal(error: &PackError) -> StatusCode {
    match error.code {
        ErrorCode::LimitExceeded => StatusCode::INSUFFICIENT_STORAGE,
        ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::NOT_FOUND,
    }
}

async fn blocking<T: Send + 'static>(
    site: &Arc<Site>,
    work: impl FnOnce(&Site) -> PackResult<T> + Send + 'static,
) -> Result<T, StatusCode> {
    let site = Arc::clone(site);
    tokio::task::spawn_blocking(move || work(&site))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|error| refusal(&error))
}

async fn authority(State(site): State<Arc<Site>>) -> Response {
    let kind = [(header::CONTENT_TYPE, "application/x-x509-ca-cert")];
    (kind, site.authority.clone()).into_response()
}

async fn file(
    State(site): State<Arc<Site>>,
    Parameter((pack, path)): Parameter<(String, String)>,
) -> Result<Response, StatusCode> {
    if pack != site.pack {
        return Err(StatusCode::NOT_FOUND);
    }
    let (kind, content) = blocking(&site, move |site| {
        let page = site.packs.nearby_page(&site.pack)?;
        site.packs
            .screen_file(&site.pack, &format!("{page}/{path}"))
    })
    .await?;
    Ok(([(header::CONTENT_TYPE, kind)], content).into_response())
}

async fn shared(
    State(site): State<Arc<Site>>,
    Parameter(id): Parameter<String>,
) -> Result<Response, StatusCode> {
    let content = blocking(&site, move |site| {
        site.own_box(&id)?;
        site.boxes.shared(&id)
    })
    .await?;
    let kind = [(header::CONTENT_TYPE, "application/octet-stream")];
    Ok((kind, content).into_response())
}

async fn put(
    State(site): State<Arc<Site>>,
    Parameter(id): Parameter<String>,
    content: Bytes,
) -> Result<Response, StatusCode> {
    let item = blocking(&site, move |site| {
        site.own_box(&id)?;
        site.boxes.put(&id, &content)
    })
    .await?;
    let answer = axum::Json(serde_json::json!({"item": item}));
    Ok((StatusCode::CREATED, answer).into_response())
}

async fn room(
    State(site): State<Arc<Site>>,
    Parameter(id): Parameter<String>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    let asked = id.clone();
    blocking(&site, move |site| site.own_box(&asked)).await?;
    let (send, receive) = site.rooms.join(&id).ok_or(StatusCode::TOO_MANY_REQUESTS)?;
    let own = site
        .members
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ended = site.ended.clone();
    Ok(upgrade
        .max_message_size(MOST_FRAME)
        .max_frame_size(MOST_FRAME)
        .on_upgrade(move |socket| relay(socket, own, send, receive, ended)))
}

/// Passes sealed frames between the members of a room. Nothing is kept.
async fn relay(
    mut socket: WebSocket,
    own: u64,
    send: broadcast::Sender<Frame>,
    mut receive: broadcast::Receiver<Frame>,
    ended: watch::Receiver<bool>,
) {
    let over = off(ended);
    tokio::pin!(over);
    let mut ping = tokio::time::interval(PING);
    let mut heard = tokio::time::Instant::now();
    loop {
        let told = tokio::select! {
            () = &mut over => return,
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE {
                    return;
                }
                socket.send(Message::Ping(Bytes::new())).await
            }
            frame = receive.recv() => match frame {
                Ok((from, frame)) if from != own => socket.send(Message::Binary(frame)).await,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => Ok(()),
                Err(broadcast::error::RecvError::Closed) => return,
            },
            message = socket.recv() => {
                heard = tokio::time::Instant::now();
                match message {
                    Some(Ok(Message::Binary(frame))) => {
                        drop(send.send((own, frame)));
                        Ok(())
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => Ok(()),
                    _ => return,
                }
            }
        };
        if told.is_err() {
            return;
        }
    }
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// Answers only to its own address and lets a page talk to nothing else.
async fn guard(State(site): State<Arc<Site>>, request: Request, next: Next) -> Response {
    if *site.ended.borrow() {
        return StatusCode::GONE.into_response();
    }
    let headers = request.headers();
    let ours = text(headers, header::HOST).is_some_and(|host| site.place.is(host));
    let sameness = text(headers, header::ORIGIN).is_none_or(|from| {
        from.strip_prefix("https://")
            .is_some_and(|from| site.place.is(from))
    });
    if !ours || !sameness {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    let mut response = next.run(request).await;
    let sockets = [site.place.origin(), site.place.numeric()]
        .map(|origin| origin.replacen("https", "wss", 1))
        .join(" ");
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; \
         font-src 'self'; media-src blob:; connect-src 'self' {sockets}; worker-src 'self'; \
         manifest-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"
    );
    let rights = "camera=(self), microphone=(self), xr-spatial-tracking=(self), \
                  publickey-credentials-get=(self), publickey-credentials-create=(self), \
                  geolocation=(), payment=(), usb=(), serial=(), bluetooth=()";
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-security-policy", policy.as_str()),
        ("permissions-policy", rights),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cache-control", "no-store"),
    ] {
        if let Ok(value) = value.parse() {
            headers.insert(name, value);
        }
    }
    response
}
