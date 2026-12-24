use std::{
    io,
    net::TcpListener,
    time::{Duration, Instant},
};
use zk_relay::{bridge, Room};
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    listen: std::net::SocketAddr,
    session: [u8; 32],
    peers: [[u8; 32]; 2],
    tokens: [[u8; 32]; 2],
    timeout_seconds: u32,
    max_connections: u32,
    /// How long the two devices may meet again and again. Without it they meet once.
    #[serde(default)]
    stay_open_seconds: u32,
}
const LONGEST: u32 = 366 * 24 * 60 * 60;
fn main() -> io::Result<()> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    let file = std::env::args_os().nth(1).ok_or_else(bad)?;
    let cfg: Config = serde_json::from_reader(std::fs::File::open(file)?)?;
    if !(1..=3600).contains(&cfg.timeout_seconds)
        || !(2..=1024).contains(&cfg.max_connections)
        || cfg.stay_open_seconds > LONGEST
    {
        return Err(bad());
    }
    let mut room = Room::new(cfg.session, cfg.peers, cfg.tokens).ok_or_else(bad)?;
    let listener = TcpListener::bind(cfg.listen)?;
    listener.set_nonblocking(true)?;
    println!("{}", listener.local_addr()?);
    let timeout = Duration::from_secs(u64::from(cfg.timeout_seconds));
    if cfg.stay_open_seconds == 0 {
        return meet(&mut room, &listener, timeout, cfg.max_connections)?
            .ok_or(io::ErrorKind::TimedOut.into());
    }
    let end = Instant::now() + Duration::from_secs(u64::from(cfg.stay_open_seconds));
    while Instant::now() < end {
        let started = Instant::now();
        let limit = timeout.min(end.saturating_duration_since(started));
        let met = meet(&mut room, &listener, limit, cfg.max_connections);
        if !matches!(met, Ok(None)) {
            room.reopen();
        }
        if !matches!(met, Ok(Some(()))) && started.elapsed() < limit {
            // WHY: a broken or wrong connection only slows the relay down, it does not end it.
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}
/// Waits for both devices and carries their frames until one of them leaves.
fn meet(
    room: &mut Room,
    listener: &TcpListener,
    timeout: Duration,
    most: u32,
) -> io::Result<Option<()>> {
    let deadline = Instant::now() + timeout;
    let mut attempts = 0;
    while Instant::now() < deadline && attempts < most {
        match listener.accept() {
            Ok((socket, _)) => {
                attempts += 1;
                socket.set_nonblocking(false)?;
                if let Ok(Some((a, b))) = room.join_until(socket, deadline) {
                    for s in [&a, &b] {
                        s.set_read_timeout(Some(timeout))?;
                        s.set_write_timeout(Some(timeout))?
                    }
                    return match bridge(a, b) {
                        Err(e) if !is_end(e.kind()) => Err(e),
                        _ => Ok(Some(())),
                    };
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}
fn is_end(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
    )
}
