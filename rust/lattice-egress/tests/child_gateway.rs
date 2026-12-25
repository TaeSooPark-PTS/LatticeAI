//! Programs that connect by themselves, on their way through the outbound proxy.
#![cfg(unix)]

use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_egress::child::{confine, is_enforced, ChildGateway, ChildReach};
use lattice_egress::credentials::Vault;
use lattice_egress::egressd::{EgressdProgram, ProgramPin};
use lattice_egress::permit::{PermitDesk, PolicyChange};
use lattice_egress::proxy::{
    with_carried, Carried, ChainJournal, EgressAction, EgressJournal, OutboundProxy,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct World {
    journal: Arc<ChainJournal>,
    proxy: Arc<OutboundProxy>,
    port: u16,
}

/// A server that sends back what it gets, reached by an address that is not the loopback one.
async fn world(daemon: bool) -> World {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut from, mut to) = stream.split();
                let _ = tokio::io::copy(&mut from, &mut to).await;
            });
        }
    });
    let journal = Arc::new(ChainJournal::default());
    let kept: Arc<dyn EgressJournal> = Arc::<ChainJournal>::clone(&journal);
    let desk = Arc::new(PermitDesk::new(1).expect("desk"));
    let vault = Arc::new(Vault::default());
    let proxy = if daemon {
        let path = std::path::PathBuf::from(env!("CARGO_BIN_EXE_lattice-egressd"));
        let pin = ProgramPin::of_file(&path).expect("pin");
        OutboundProxy::through_daemon(EgressdProgram { path, pin }, desk, vault, kept)
    } else {
        OutboundProxy::direct(desk, vault, kept)
    };
    World {
        journal,
        proxy: Arc::new(proxy),
        port,
    }
}

impl World {
    async fn gateway(&self) -> ChildGateway {
        let host = format!("0.0.0.0:{}", self.port);
        ChildGateway::open_on([host], Arc::clone(&self.proxy))
            .await
            .expect("gateway")
    }

    fn sent(&self) -> Vec<EgressAction> {
        let links = self.journal.links();
        links.iter().map(|link| link.event.action).collect()
    }
}

fn parts(gateway: &ChildGateway) -> (String, String) {
    let url = gateway.url();
    let (user, address) = url
        .trim_start_matches("http://")
        .split_once('@')
        .expect("address");
    (STANDARD.encode(user), address.to_owned())
}

async fn ask(gateway: &ChildGateway, line: &str, password: Option<&str>) -> (TcpStream, String) {
    let (known, address) = parts(gateway);
    let mut stream = TcpStream::connect(address).await.expect("connect");
    let password = password.unwrap_or(&known);
    let head = format!("{line} HTTP/1.1\r\nProxy-Authorization: Basic {password}\r\n\r\n");
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => answer.push(byte),
            Err(_) => break,
        }
    }
    let status = String::from_utf8_lossy(&answer);
    let status = status.split(' ').nth(1).unwrap_or_default().to_owned();
    (stream, status)
}

async fn carries_and_ends(daemon: bool) {
    let world = world(daemon).await;
    let gateway = world.gateway().await;
    let line = format!("CONNECT 0.0.0.0:{}", world.port);
    let (mut stream, status) = ask(&gateway, &line, None).await;
    assert_eq!(status, "200");
    let content: Vec<u8> = (0..1_500_000u32).map(|n| (n % 251) as u8).collect();
    let (mut from, mut to) = stream.split();
    let mut back = vec![0u8; content.len()];
    let (written, read) = tokio::join!(to.write_all(&content), from.read_exact(&mut back));
    written.expect("written");
    read.expect("read");
    assert!(back == content);
    assert_eq!(world.sent(), [EgressAction::Send; 3]);
    let links = world.journal.links();
    assert!(links
        .iter()
        .all(|link| link.event.purpose == "child program"));

    world
        .proxy
        .apply(PolicyChange::Withdrawn)
        .await
        .expect("new");
    let ended = tokio::time::timeout(Duration::from_secs(2), stream.read_u8()).await;
    assert!(ended.expect("ends at once").is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_is_paid_for_by_the_block_and_ends_with_its_permit() {
    carries_and_ends(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_through_the_daemon_does_the_same() {
    carries_and_ends(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_named_hosts_open_and_only_with_the_password() {
    let world = world(false).await;
    let gateway = world.gateway().await;
    let port = world.port;
    for (line, password, expected) in [
        (
            format!("CONNECT 0.0.0.0:{port}"),
            Some("d3Jvbmc6cGFzcw=="),
            "407",
        ),
        (format!("CONNECT 127.0.0.1:{port}"), None, "403"),
        ("CONNECT 0.0.0.0:443".to_owned(), None, "403"),
        (format!("CONNECT a@0.0.0.0:{port}"), None, "403"),
        (format!("GET http://0.0.0.0:{port}/"), None, "405"),
    ] {
        let (_, status) = ask(&gateway, &line, password).await;
        assert_eq!(status, expected, "{line}");
    }
    assert!(world.sent().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_with_private_data_and_a_web_page_gets_no_tunnel() {
    let world = world(false).await;
    let both = Carried {
        private_data: true,
        tainted_input: true,
    };
    let gateway = with_carried(both, world.gateway()).await;
    let line = format!("CONNECT 0.0.0.0:{}", world.port);
    assert_eq!(ask(&gateway, &line, None).await.1, "502");
    assert_eq!(world.sent(), [EgressAction::Refused]);
}

async fn run(program: &str, args: &[&str], reach: ChildReach<'_>) -> Output {
    let command = confine(program, args, reach);
    tokio::process::Command::from(command)
        .output()
        .await
        .expect("start")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_program_reaches_only_what_it_was_given() {
    if !is_enforced() {
        return;
    }
    let world = world(false).await;
    let gateway = world.gateway().await;
    let direct = format!("telnet://127.0.0.1:{}", world.port);
    let ask = ["--noproxy", "*", "-sS", "-m", "2", direct.as_str()];
    let connects = |output: &Output| {
        let told = String::from_utf8_lossy(&output.stderr);
        !told.contains("Failed to connect") && !told.contains("Could not connect")
    };
    let machine = run("/usr/bin/curl", &ask, ChildReach::ThisMachine).await;
    assert!(connects(&machine), "{machine:?}");
    for reach in [ChildReach::Nothing, ChildReach::Through(&gateway)] {
        let output = run("/usr/bin/curl", &ask, reach).await;
        assert!(!connects(&output), "{reach:?}: {output:?}");
    }
    let named = ["-sS", "-m", "5", "https://example.com/"];
    let output = run("/usr/bin/curl", &named, ChildReach::Nothing).await;
    assert_eq!(output.status.code(), Some(6), "{output:?}");

    let through = format!("https://0.0.0.0:{}/", world.port);
    let ask = ["-sS", "-m", "2", through.as_str()];
    let _ = run("/usr/bin/curl", &ask, ChildReach::Through(&gateway)).await;
    assert!(world.sent().contains(&EgressAction::Send));
}

#[test]
fn a_missing_program_does_not_start() {
    for program in ["lattice-no-such-program", "/no/such/program"] {
        let started = confine(program, ["x"], ChildReach::Nothing).spawn();
        let error = started.expect_err("missing");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}

/// Interpreters and package tools as people have them, in a folder of their own.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs python3, node, npm, pip, uv and git"]
async fn well_known_tools_work_within_their_reach() {
    assert!(is_enforced());
    let world = world(false).await;
    let gateway = world.gateway().await;
    let folder = tempfile::tempdir().expect("folder");
    let place = folder.path().display().to_string();
    let python = "
import multiprocessing as m, asyncio, urllib.request, http.server, threading, subprocess, sqlite3
if __name__ == '__main__':
    m.set_start_method('forkserver')
    with m.Manager() as shared:
        kept = shared.dict()
        kept['a'] = 1
        with m.Pool(2) as pool:
            assert pool.map(abs, [-1, -2]) == [1, 2]
        assert kept['a'] == 1
    served = http.server.ThreadingHTTPServer(('127.0.0.1', 0), http.server.SimpleHTTPRequestHandler)
    threading.Thread(target=served.serve_forever, daemon=True).start()
    address = 'http://localhost:%d/' % served.server_port
    for _ in range(200):
        assert urllib.request.urlopen(address).status == 200
    async def many():
        ends = [await asyncio.open_connection('127.0.0.1', served.server_port) for _ in range(50)]
        for _, end in ends:
            end.close()
    asyncio.run(many())
    print('fine')
";
    let node = "
const http = require('http'), net = require('net'), cp = require('child_process');
const server = http.createServer((_, answer) => answer.end('word'));
server.listen(0, '127.0.0.1', async () => {
  const told = await (await fetch(`http://localhost:${server.address().port}/`)).text();
  const local = net.createServer((end) => end.end('x')).listen('pipe', () => {
    net.connect('pipe').on('data', () => {
      const child = cp.fork('-e', ['process.send(1)'], { execArgv: [] , stdio: 'ignore' });
      child.on('error', () => {});
      console.log(told === 'word' ? 'fine' : 'wrong');
      process.exit(0);
    });
  });
});
";
    let file = folder.path().join("work.py");
    std::fs::write(&file, python).expect("file");
    for (program, args) in [
        ("python3", vec![file.to_str().expect("path")]),
        ("node", vec!["-e", node]),
    ] {
        let mut command = confine(program, args, ChildReach::ThisMachine);
        command.current_dir(folder.path());
        let output = tokio::process::Command::from(command).output().await;
        let output = output.expect("start");
        assert_eq!(output.stdout, b"fine\n", "{program}: {output:?}");
    }
    let git = ["init", "-q", place.as_str()];
    assert!(run("git", &git, ChildReach::Nothing).await.status.success());
    let index = format!("https://0.0.0.0:{}/", world.port);
    let target = format!("--target={place}");
    for (program, args) in [
        (
            "npm",
            vec![
                "view",
                "left-pad",
                "--fetch-retries=0",
                "--registry",
                &index,
            ],
        ),
        (
            "pip",
            vec!["download", "six", "--retries=0", "-d", &place, "-i", &index],
        ),
        (
            "uv",
            vec!["pip", "install", "six", &target, "--index-url", &index],
        ),
        ("git", vec!["ls-remote", &index]),
    ] {
        let before = world.sent().len();
        let mut command = confine(program, &args, ChildReach::Through(&gateway));
        for theirs in ["npm_config_https_proxy", "npm_config_noproxy"] {
            command.env_remove(theirs);
        }
        let output = tokio::process::Command::from(command).output().await;
        let output = output.expect("start");
        let told = String::from_utf8_lossy(&output.stderr);
        println!("{program}: {}", told.lines().next().unwrap_or_default());
        assert!(world.sent().len() > before, "{program}: {output:?}");
    }
}
