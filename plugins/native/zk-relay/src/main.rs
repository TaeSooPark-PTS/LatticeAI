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
}
fn main() -> io::Result<()> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    let file = std::env::args_os().nth(1).ok_or_else(bad)?;
    let cfg: Config = serde_json::from_reader(std::fs::File::open(file)?)?;
    if !(1..=3600).contains(&cfg.timeout_seconds) || !(2..=1024).contains(&cfg.max_connections) {
        return Err(bad());
    }
    let mut room = Room::new(cfg.session, cfg.peers, cfg.tokens).ok_or_else(bad)?;
    let listener = TcpListener::bind(cfg.listen)?;
    listener.set_nonblocking(true)?;
    println!("{}", listener.local_addr()?);
    let timeout = Duration::from_secs(u64::from(cfg.timeout_seconds));
    let deadline = Instant::now() + timeout;
    let mut attempts = 0;
    while Instant::now() < deadline && attempts < cfg.max_connections {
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
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                            ) =>
                        {
                            Ok(())
                        }
                        other => other,
                    };
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}
