//! Small mail servers on this computer, and a host whose streams reach them through TCP.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Blob, BlobId, Completion, CompletionRequest, EffectRequest, ErrorCode, Grant, GraphNode, Host,
    HttpRequest, HttpResponse, LogLevel, Outcome, Pack, PackError, PackResult, StoreEntry, StoreOp,
    StreamId, StreamProtocol, StreamRequest, Subgraph,
};
use local_mail_pack::LocalMail;
use serde_json::Value;

/// Mails of the servers, how they behave and what they saw.
#[derive(Debug, Default)]
pub struct State {
    pub mails: BTreeMap<u32, String>,
    pub trash: BTreeMap<u32, String>,
    pub validity: u32,
    pub extensions: &'static str,
    pub commands: Vec<String>,
    /// Recipients and content of every mail that was accepted.
    pub sent: Vec<(Vec<String>, String)>,
    pub refused_recipient: &'static str,
    /// Closes the connection instead of confirming a mail.
    pub hangs_up: bool,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn seen(state: &Mutex<State>) -> MutexGuard<'_, State> {
    lock(state)
}

fn numbers(list: &str) -> Vec<u32> {
    list.split(',')
        .filter_map(|number| number.parse().ok())
        .collect()
}

fn imap(mut stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    stream.write_all(b"* OK ready\r\n")?;
    let mut marked = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        let (tag, command) = line.split_once(' ').unwrap_or((line, ""));
        let mut state = lock(state);
        state.commands.push(command.into());
        let words: Vec<&str> = command.split(' ').collect();
        let mut answer = Vec::new();
        match words[..] {
            ["CAPABILITY"] => {
                answer = format!("* CAPABILITY IMAP4rev1 {}\r\n", state.extensions).into_bytes();
            }
            ["EXAMINE" | "SELECT", ..] => {
                answer = format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY {}] valid\r\n",
                    state.mails.len(),
                    state.validity
                )
                .into_bytes();
            }
            ["UID", "SEARCH", "ALL"] => {
                let all: Vec<String> = state.mails.keys().map(u32::to_string).collect();
                answer = format!("* SEARCH {}\r\n", all.join(" ")).into_bytes();
            }
            ["UID", "FETCH", number, ..] => {
                if let Some(mail) = number
                    .parse()
                    .ok()
                    .and_then(|number: u32| state.mails.get(&number))
                {
                    answer = format!(
                        "* 1 FETCH (UID {number} BODY[]<0> {{{}}}\r\n{mail})\r\n",
                        mail.len()
                    )
                    .into_bytes();
                }
            }
            ["UID", "MOVE", list, _] => {
                for number in numbers(list) {
                    if let Some(mail) = state.mails.remove(&number) {
                        state.trash.insert(number, mail);
                    }
                }
            }
            ["UID", "STORE", list, ..] => marked = numbers(list),
            ["UID", "EXPUNGE", list] => {
                for number in numbers(list)
                    .into_iter()
                    .filter(|number| marked.contains(number))
                {
                    state.mails.remove(&number);
                }
            }
            _ => {
                stream.write_all(format!("{tag} BAD unknown\r\n").as_bytes())?;
                continue;
            }
        }
        stream.write_all(&answer)?;
        stream.write_all(format!("{tag} OK done\r\n").as_bytes())?;
    }
}

fn smtp(mut stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut recipients = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        if let Some(recipient) = line.strip_prefix("RCPT TO:") {
            let refused = lock(state).refused_recipient;
            if recipient == format!("<{refused}>") {
                stream.write_all(b"550-no\r\n550 nobody here\r\n")?;
                continue;
            }
            recipients.push(recipient.trim_matches(['<', '>']).to_owned());
        } else if line == "DATA" {
            stream.write_all(b"354 go on\r\n")?;
            let mut mail = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line)?;
                if line == ".\r\n" || line.is_empty() {
                    break;
                }
                mail.push_str(&line);
            }
            let mut state = lock(state);
            state.sent.push((std::mem::take(&mut recipients), mail));
            if state.hangs_up {
                return Ok(());
            }
        } else if line == "QUIT" {
            return Ok(());
        }
        stream.write_all(b"250-fine\r\n250 done\r\n")?;
    }
}

type Serve = fn(TcpStream, &Mutex<State>) -> std::io::Result<()>;

/// Addresses of the servers for reading and for sending.
pub type Addresses = (SocketAddr, SocketAddr);

/// Starts both servers, which live as long as the test.
pub fn servers(state: State) -> std::io::Result<(Addresses, Arc<Mutex<State>>)> {
    let state = Arc::new(Mutex::new(state));
    let start = |serve: Serve| -> std::io::Result<SocketAddr> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                std::thread::spawn(move || drop(serve(stream, &state)));
            }
        });
        Ok(address)
    };
    let addresses = (start(imap)?, start(smtp)?);
    Ok((addresses, state))
}

/// Everything from the usual test host, with streams that reach the servers.
pub struct Wired {
    pub memory: MemoryHost,
    pub imap: SocketAddr,
    pub smtp: SocketAddr,
    streams: Mutex<HashMap<u32, TcpStream>>,
}

impl Wired {
    pub fn new((imap, smtp): Addresses) -> PackResult<Self> {
        Ok(Self {
            memory: MemoryHost::for_pack::<LocalMail>()?,
            imap,
            smtp,
            streams: Mutex::default(),
        })
    }

    pub fn run(&self, action: &str, input: Value) -> PackResult<Outcome> {
        let request = self.memory.request(action, input);
        self.memory.check_request(&request)?;
        let outcome = LocalMail.invoke(self, &request)?;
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
        assert_eq!(request.credential.as_deref(), Some("집 메일"));
        let address = match request.protocol {
            StreamProtocol::Imap => self.imap,
            StreamProtocol::Smtp => self.smtp,
            _ => return Err(PackError::unsupported("another protocol")),
        };
        assert_eq!(request.address, address.to_string());
        let stream = TcpStream::connect(address).map_err(|error| gone(&error))?;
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
