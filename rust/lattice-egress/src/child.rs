//! Programs that this one starts and that would connect by themselves.
//!
//! [`confine`] lets a program reach nothing outside this machine. One that has to gets a
//! [`ChildGateway`], a door on the loopback address that opens the hosts it was made for, on
//! the way through the outbound proxy.

use std::ffi::OsStr;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
#[cfg(any(target_os = "macos", windows))]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::OnceLock;
use std::time::Duration;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use lattice_base::runtime::org_limits;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use lattice_sys::reach::{self, Reach};
use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use crate::client::{offline, Client};
use crate::http_client::{HttpClientSpec, HttpPurpose};
use crate::proxy::{carried_here, Carried, EgressTunnel, OutboundProxy};

const LONGEST_HEAD: usize = 8 * 1024;
const HEAD_LIMIT: Duration = Duration::from_secs(10);
const USER: &str = "lattice";
/// Keeps well-known tools from asking for updates or sending statistics on their own.
const QUIET: [(&str, &str); 8] = [
    ("DO_NOT_TRACK", "1"),
    ("HF_HUB_DISABLE_TELEMETRY", "1"),
    ("HF_HUB_OFFLINE", "1"),
    ("TRANSFORMERS_OFFLINE", "1"),
    ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
    ("PIP_NO_INDEX", "1"),
    ("HOMEBREW_NO_AUTO_UPDATE", "1"),
    ("npm_config_offline", "true"),
];
const PROXY_VARIABLES: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// What a started program may connect to.
#[derive(Debug, Clone, Copy)]
pub enum ChildReach<'a> {
    Nothing,
    /// Services on this machine, for builds whose parts talk to each other.
    ThisMachine,
    /// Only the hosts of this gateway.
    Through(&'a ChildGateway),
    /// The hosts of this gateway, and programs on this machine that ask it something.
    Serving(&'a ChildGateway),
}

/// Whether the system holds a program of [`confine`] to its reach.
#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
pub fn is_enforced() -> bool {
    cfg!(target_os = "macos")
}

/// Whether the system keeps a program of [`confine`] on this machine.
///
/// The installer sets that up once. Services on this machine stay open even to a program that
/// should reach nothing, because Windows has one rule for all.
#[cfg(windows)]
pub fn is_enforced() -> bool {
    static ENFORCED: OnceLock<bool> = OnceLock::new();
    if let Some(enforced) = ENFORCED.get() {
        return *enforced;
    }
    let checked = keeper().and_then(|keeper| {
        let ended = Command::new(keeper).arg(lattice_sys::held::CHECK).status();
        ended.ok()?.code()
    });
    // WHY: without a network nothing can be told, so it is asked again the next time.
    if checked == Some(i32::from(lattice_sys::held::UNKNOWN)) {
        return false;
    }
    *ENFORCED.get_or_init(|| checked == Some(0))
}

/// The program that starts others so that Windows keeps them on this machine.
#[cfg(windows)]
fn keeper() -> Option<&'static Path> {
    static KEEPER: OnceLock<Option<PathBuf>> = OnceLock::new();
    KEEPER
        .get_or_init(|| lattice_base::helpers::find("lattice-egressd"))
        .as_deref()
}

/// Whether the system holds a program of [`confine`] to its reach.
///
/// On Linux a container or an old kernel may lack what that takes.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub fn is_enforced() -> bool {
    reach::is_held()
}

/// A command for `program` that cannot connect beyond `reach`.
///
/// Where [`is_enforced`] is false, only the proxy variables steer the program.
pub fn confine(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    reach: ChildReach<'_>,
) -> Command {
    let mut command = launcher(program.as_ref(), reach);
    command.args(args);
    match reach {
        ChildReach::Through(gateway) | ChildReach::Serving(gateway) => gateway.show(&mut command),
        ChildReach::Nothing | ChildReach::ThisMachine => {
            for name in PROXY_VARIABLES {
                command.env_remove(name);
            }
        }
    }
    if offline() || !org_limits::current().outside_network {
        command.envs(QUIET);
    }
    command
}

#[cfg(target_os = "macos")]
fn launcher(program: &OsStr, reach: ChildReach<'_>) -> Command {
    let Some(found) = locate(program) else {
        // WHY: a program that is missing must fail to start, not end with a code of the launcher.
        return Command::new(Path::new("/nonexistent").join(program));
    };
    lattice_base::sandbox_cmd::seatbelt_command(
        lattice_base::sandbox_cmd::sandbox_exec_path(),
        &profile(reach),
        &[],
        &found,
    )
}

#[cfg(target_os = "macos")]
fn locate(program: &OsStr) -> Option<PathBuf> {
    let given = Path::new(program);
    if given.components().count() > 1 {
        return (given.is_relative() || given.exists()).then(|| given.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(given))
        .find(|candidate| candidate.is_file())
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn launcher(program: &OsStr, wanted: ChildReach<'_>) -> Command {
    let mut command = Command::new(program);
    let reach = match wanted {
        ChildReach::Nothing => Reach::Nothing,
        ChildReach::ThisMachine | ChildReach::Serving(_) => Reach::ThisMachine,
        ChildReach::Through(gateway) => Reach::Port(gateway.address.port()),
    };
    reach::hold(&mut command, reach);
    command
}

#[cfg(windows)]
fn launcher(program: &OsStr, _: ChildReach<'_>) -> Command {
    let Some(keeper) = keeper() else {
        return Command::new(program);
    };
    let Some(found) = locate(program) else {
        // WHY: a program that is missing must fail to start, not end with a code of the launcher.
        return Command::new(Path::new(r"C:\nonexistent").join(program));
    };
    let mut command = Command::new(keeper);
    command.arg(lattice_sys::held::HOLD).arg(found);
    command
}

/// Where Windows would find `program`, for the folders that the search path names.
#[cfg(windows)]
fn locate(program: &OsStr) -> Option<PathBuf> {
    let named = |path: PathBuf| {
        let mut longer = path.clone().into_os_string();
        longer.push(".exe");
        [path, PathBuf::from(longer)]
            .into_iter()
            .find(|path| path.extension().is_some() && path.is_file())
    };
    let given = Path::new(program);
    if given.components().count() > 1 {
        return named(given.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|folder| named(folder.join(given)))
}

#[cfg(not(any(
    target_os = "macos",
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
fn launcher(program: &OsStr, _: ChildReach<'_>) -> Command {
    Command::new(program)
}

/// The later rule wins, so everything on the network is closed but what follows.
#[cfg(target_os = "macos")]
fn profile(reach: ChildReach<'_>) -> String {
    let mut rules = String::from("(version 1)\n(allow default)\n(deny network*)\n");
    match reach {
        ChildReach::Nothing => {}
        ChildReach::ThisMachine | ChildReach::Serving(_) => rules.push_str(concat!(
            "(allow network* (local ip \"localhost:*\"))\n",
            "(allow network-outbound (remote ip \"localhost:*\"))\n",
            "(allow network-bind (local unix-socket))\n",
            "(allow network-inbound (local unix-socket))\n",
            "(allow network-outbound (remote unix-socket (subpath \"/private/tmp\")))\n",
            "(allow network-outbound (remote unix-socket (subpath \"/private/var/folders\")))\n",
        )),
        ChildReach::Through(gateway) => rules.push_str(
            &lattice_base::sandbox_cmd::seatbelt_loopback_port_rule(gateway.address.port()),
        ),
    }
    rules
}

/// A door to a few hosts for one program. It closes, with its connections, when it is dropped.
#[derive(Debug)]
pub struct ChildGateway {
    address: SocketAddr,
    secret: String,
    /// Ends with the connections it serves when it is dropped.
    _task: JoinSet<()>,
}

struct Door {
    client: Client,
    hosts: Vec<String>,
    expected: String,
    carried: Carried,
}

impl ChildGateway {
    /// Opens `hosts`, each on the port of HTTPS or on the one after its name. A name that begins
    /// with a dot stands for all below it.
    ///
    /// What [`crate::proxy::with_carried`] declares here holds for everything the program sends.
    pub async fn open(hosts: impl IntoIterator<Item = impl Into<String>>) -> io::Result<Self> {
        Self::start(hosts.into_iter().map(Into::into).collect(), None).await
    }

    /// The same, on this proxy instead of the installed one.
    pub async fn open_on(
        hosts: impl IntoIterator<Item = impl Into<String>>,
        proxy: Arc<OutboundProxy>,
    ) -> io::Result<Self> {
        Self::start(hosts.into_iter().map(Into::into).collect(), Some(proxy)).await
    }

    async fn start(hosts: Vec<String>, proxy: Option<Arc<OutboundProxy>>) -> io::Result<Self> {
        let mut random = [0u8; 24];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let secret = URL_SAFE_NO_PAD.encode(random);
        let client = HttpClientSpec::new(HttpPurpose::ChildProgram)
            .bypass_proxy()
            .build()
            .map_err(io::Error::other)?;
        let door = Arc::new(Door {
            client: match proxy {
                Some(proxy) => client.through(proxy),
                None => client,
            },
            hosts: hosts.iter().map(|host| host.to_ascii_lowercase()).collect(),
            expected: format!("Basic {}", STANDARD.encode(format!("{USER}:{secret}"))),
            carried: carried_here(),
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let mut task = JoinSet::new();
        task.spawn(async move {
            let mut visitors = JoinSet::new();
            loop {
                tokio::select! {
                    arrived = listener.accept() => if let Ok((stream, _)) = arrived {
                        visitors.spawn(Arc::clone(&door).serve(stream));
                    },
                    Some(_) = visitors.join_next() => {}
                }
            }
        });
        Ok(Self {
            address,
            secret,
            _task: task,
        })
    }

    /// Tells a program to use this gateway, which it may ignore unless [`confine`] made it.
    pub fn show(&self, command: &mut Command) {
        let address = self.url();
        for name in PROXY_VARIABLES {
            command.env(name, &address);
        }
        command.env("NO_PROXY", "localhost,127.0.0.1,::1");
        command.env("no_proxy", "localhost,127.0.0.1,::1");
        // WHY: Node ignores the variables of a proxy unless this one is set.
        command.env("NODE_USE_ENV_PROXY", "1");
    }

    /// The loopback port this gateway listens on, suitable for pinning a sandbox rule.
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// The address that a program takes as its proxy. It holds the password of this gateway.
    pub fn url(&self) -> String {
        format!("http://{USER}:{}@{}", self.secret, self.address)
    }
}

impl Door {
    async fn serve(self: Arc<Self>, mut stream: TcpStream) {
        let head = tokio::time::timeout(HEAD_LIMIT, read_head(&mut stream)).await;
        let Ok(Some(head)) = head else {
            return;
        };
        let answer = match self.admit(&head) {
            Err(answer) => answer,
            Ok(url) => match self.tunnel(url).await {
                Err(_) => "502 Bad Gateway",
                Ok(tunnel) => {
                    let opened = b"HTTP/1.1 200 Connection established\r\n\r\n";
                    if stream.write_all(opened).await.is_ok() {
                        // WHY: both ends see for themselves that the stream has ended.
                        let _ = tunnel.carry(stream).await;
                    }
                    return;
                }
            },
        };
        let extra = if answer.starts_with("407") {
            "Proxy-Authenticate: Basic realm=\"lattice\"\r\n"
        } else {
            ""
        };
        let refusal =
            format!("HTTP/1.1 {answer}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n");
        // WHY: a program that hung up needs no answer.
        let _ = stream.write_all(refusal.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    async fn tunnel(&self, url: Url) -> Result<EgressTunnel, crate::Error> {
        let client = self.client.clone().for_origin(url.as_str());
        client.open_tunnel(url, self.carried).await
    }

    /// The host that a request asks for, or the status that refuses it.
    fn admit(&self, head: &str) -> Result<Url, &'static str> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let known = lines
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"))
            .any(|(_, given)| same(given.trim().as_bytes(), self.expected.as_bytes()));
        if !known {
            return Err("407 Proxy Authentication Required");
        }
        if first.next() != Some("CONNECT") {
            return Err("405 Method Not Allowed");
        }
        let target = first.next().unwrap_or_default();
        let url = Url::parse(&format!("https://{target}/")).map_err(|_| "400 Bad Request")?;
        let bare = url.username().is_empty() && url.password().is_none() && url.path() == "/";
        let host = url.host_str().unwrap_or_default();
        if bare && self.opens(host, url.port()) {
            Ok(url)
        } else {
            Err("403 Forbidden")
        }
    }

    fn opens(&self, host: &str, port: Option<u16>) -> bool {
        let host = host.trim_end_matches('.');
        self.hosts.iter().any(|open| {
            let (name, open_port) = match open.rsplit_once(':') {
                Some((name, given)) => (name, given.parse().ok()),
                None => (open.as_str(), None),
            };
            port == open_port
                && match name.strip_prefix('.') {
                    Some(parent) => host == parent || host.ends_with(name),
                    None => host == name,
                }
        })
    }
}

fn same(given: &[u8], expected: &[u8]) -> bool {
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0, |differs, (a, b)| differs | (a ^ b))
            == 0
}

/// Reads up to the empty line. Whatever follows it must wait for the answer.
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= LONGEST_HEAD {
            return None;
        }
        head.push(stream.read_u8().await.ok()?);
    }
    String::from_utf8(head).ok()
}
