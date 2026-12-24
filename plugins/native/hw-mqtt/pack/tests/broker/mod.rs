//! A small broker on this computer, and a host whose streams reach it through TCP.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hw_mqtt_pack::packet::received;
use hw_mqtt_pack::HwMqtt;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Blob, BlobId, Completion, CompletionRequest, EffectRequest, ErrorCode, Grant, GraphNode, Host,
    HttpRequest, HttpResponse, LogLevel, Outcome, Pack, PackError, PackResult, StoreEntry, StoreOp,
    StreamId, StreamProtocol, StreamRequest, Subgraph,
};
use serde_json::Value;

/// How the broker behaves and what it saw.
#[derive(Debug, Default)]
pub struct State {
    /// Stored messages, which every new subscriber gets first.
    pub retained: Vec<(String, String)>,
    /// Packets sent to a subscriber after the stored messages.
    pub script: Vec<Vec<u8>>,
    /// Answer to a connection. 0 means welcome.
    pub welcome: u8,
    /// Answer to every topic.
    pub granted: u8,
    /// Does not confirm published messages.
    pub deaf: bool,
    /// Closes the connection after the script.
    pub hangs_up: bool,
    pub connections: usize,
    pub filters: Vec<String>,
    pub published: Vec<(String, String)>,
    pub confirmed: Vec<u16>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A message as a broker sends it.
pub fn message(topic: &str, payload: &str, number: u16, flags: u8) -> Vec<u8> {
    let mut body = (topic.len() as u16).to_be_bytes().to_vec();
    body.extend_from_slice(topic.as_bytes());
    if number > 0 {
        body.extend_from_slice(&number.to_be_bytes());
    }
    body.extend_from_slice(payload.as_bytes());
    let quality = if number > 0 { 2 } else { 0 };
    let mut out = vec![0x30 | quality | flags];
    let length = body.len();
    if length < 128 {
        out.push(length as u8);
    } else {
        out.extend_from_slice(&[(length % 128) as u8 | 0x80, (length / 128) as u8]);
    }
    out.extend_from_slice(&body);
    out
}

fn one_packet(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut byte = [0];
    stream.read_exact(&mut byte)?;
    let first = byte[0];
    let (mut length, mut place) = (0_usize, 0);
    loop {
        stream.read_exact(&mut byte)?;
        length |= usize::from(byte[0] & 0x7f) << (7 * place);
        place += 1;
        if byte[0] & 0x80 == 0 {
            break;
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok((first, body))
}

fn text(body: &[u8]) -> (String, &[u8]) {
    let length = usize::from(u16::from_be_bytes([body[0], body[1]]));
    let text = String::from_utf8_lossy(&body[2..2 + length]).into_owned();
    (text, &body[2 + length..])
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    loop {
        let (first, body) = one_packet(&mut stream)?;
        let mut state = lock(state);
        match first >> 4 {
            1 => {
                state.connections += 1;
                let (name, rest) = text(&body);
                assert_eq!((name.as_str(), &rest[..2]), ("MQTT", &[4, 2][..]));
                stream.write_all(&[0x20, 2, 0, state.welcome])?;
            }
            3 => {
                let (topic, rest) = text(&body);
                assert_eq!(first, 0x32, "quality 1, not stored, not repeated");
                let payload = String::from_utf8_lossy(&rest[2..]).into_owned();
                state.published.push((topic, payload));
                if !state.deaf {
                    stream.write_all(&received(u16::from_be_bytes([rest[0], rest[1]])))?;
                }
            }
            4 => {
                let number = u16::from_be_bytes([body[0], body[1]]);
                state.confirmed.push(number);
            }
            8 => {
                let mut rest = &body[2..];
                let mut answer = vec![body[0], body[1]];
                while !rest.is_empty() {
                    let (filter, after) = text(rest);
                    state.filters.push(filter);
                    answer.push(state.granted);
                    rest = &after[1..];
                }
                stream.write_all(&[0x90, answer.len() as u8])?;
                stream.write_all(&answer)?;
                for (topic, payload) in &state.retained {
                    stream.write_all(&message(topic, payload, 0, 1))?;
                }
                for packet in &state.script {
                    stream.write_all(packet)?;
                }
                if state.hangs_up {
                    return Ok(());
                }
            }
            12 => stream.write_all(&[0xd0, 0])?,
            _ => return Ok(()),
        }
    }
}

/// Starts a broker that lives as long as the test.
pub fn broker(state: State) -> std::io::Result<(SocketAddr, Arc<Mutex<State>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let state = Arc::new(Mutex::new(state));
    let shared = Arc::clone(&state);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = Arc::clone(&shared);
            std::thread::spawn(move || drop(serve(stream, &state)));
        }
    });
    Ok((address, state))
}

pub fn seen(state: &Mutex<State>) -> MutexGuard<'_, State> {
    lock(state)
}

/// Everything from the usual test host, with streams that reach the broker.
pub struct Wired {
    pub memory: MemoryHost,
    pub address: SocketAddr,
    streams: Mutex<HashMap<u32, TcpStream>>,
}

impl Wired {
    pub fn new(address: SocketAddr) -> PackResult<Self> {
        Ok(Self {
            memory: MemoryHost::for_pack::<HwMqtt>()?,
            address,
            streams: Mutex::default(),
        })
    }

    pub fn run(&self, action: &str, input: Value) -> PackResult<Outcome> {
        let request = self.memory.request(action, input);
        self.memory.check_request(&request)?;
        let outcome = HwMqtt.invoke(self, &request)?;
        self.memory.check_result(&request, &outcome)?;
        Ok(outcome)
    }

    pub fn open_streams(&self) -> usize {
        lock(&self.streams).len()
    }
}

fn gone(error: &std::io::Error) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

impl Host for Wired {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        self.memory.blob_read(blob, offset, length)
    }
    fn graph_search(&self, q: &str, k: &[String], l: u32) -> PackResult<Vec<GraphNode>> {
        self.memory.graph_search(q, k, l)
    }
    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.memory.graph_node(id)
    }
    fn graph_neighbors(&self, id: &str, r: &[String], l: u32) -> PackResult<Subgraph> {
        self.memory.graph_neighbors(id, r, l)
    }
    fn document_open(&self, id: &str, stage: &str) -> PackResult<Blob> {
        self.memory.document_open(id, stage)
    }
    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        self.memory.http_fetch(request)
    }
    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        self.memory.store_get(key)
    }
    fn store_scan(&self, p: &str, a: Option<&str>, l: u32) -> PackResult<Vec<StoreEntry>> {
        self.memory.store_scan(p, a, l)
    }
    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        self.memory.store_apply(operations)
    }
    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        self.memory.model_complete(request)
    }
    fn cancelled(&self) -> bool {
        self.memory.cancelled()
    }
    fn progress(&self, permille: u32, message: &str) {
        self.memory.progress(permille, message);
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.memory.log(level, message);
    }
    fn authorize(&self, effect: &EffectRequest) -> PackResult<Grant> {
        self.memory.authorize(effect)
    }
    fn emit(&self, topic: &str, payload: &Value) -> PackResult<()> {
        self.memory.emit(topic, payload)
    }

    fn stream_open(&self, request: &StreamRequest) -> PackResult<StreamId> {
        assert_eq!(request.protocol, StreamProtocol::Mqtt);
        assert_eq!(request.address, self.address.to_string());
        let stream = TcpStream::connect(self.address).map_err(|error| gone(&error))?;
        let mut streams = lock(&self.streams);
        let id = streams.len() as u32 + 1;
        streams.insert(id, stream);
        Ok(StreamId(id))
    }

    fn stream_read(&self, stream: StreamId, length: u32, wait_ms: u32) -> PackResult<Vec<u8>> {
        let streams = lock(&self.streams);
        let mut stream = &streams[&stream.0];
        let wait = Duration::from_millis(u64::from(wait_ms.max(1)));
        stream
            .set_read_timeout(Some(wait))
            .map_err(|error| gone(&error))?;
        let mut bytes = vec![0; length as usize];
        match stream.read(&mut bytes) {
            Ok(0) => Err(PackError::new(ErrorCode::Unavailable, "the stream closed")),
            Ok(count) => {
                bytes.truncate(count);
                Ok(bytes)
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Ok(Vec::new())
            }
            Err(error) => Err(gone(&error)),
        }
    }

    fn stream_write(&self, stream: StreamId, bytes: &[u8]) -> PackResult<()> {
        let streams = lock(&self.streams);
        let mut stream = &streams[&stream.0];
        stream.write_all(bytes).map_err(|error| gone(&error))
    }

    fn stream_close(&self, stream: StreamId) -> PackResult<()> {
        lock(&self.streams).remove(&stream.0);
        Ok(())
    }
}
