use std::io::{self, Read, Write};
pub const FRAME: usize = 16384;
pub fn forward(mut source: impl Read, mut destination: impl Write) -> io::Result<()> {
    let mut frame = [0; FRAME];
    source.read_exact(&mut frame)?;
    destination.write_all(&frame)
}
pub fn bridge(a: std::net::TcpStream, b: std::net::TcpStream) -> io::Result<()> {
    let left = a.try_clone()?;
    let right = b.try_clone()?;
    let pump = |mut rx: std::net::TcpStream, mut tx: std::net::TcpStream| loop {
        if let Err(e) = forward(&mut rx, &mut tx) {
            let _ = rx.shutdown(std::net::Shutdown::Both);
            let _ = tx.shutdown(std::net::Shutdown::Both);
            return Err::<(), _>(e);
        }
    };
    let worker = std::thread::spawn(move || pump(left, right));
    let result = pump(b, a);
    worker
        .join()
        .map_err(|_| io::Error::other("relay thread"))?
        .and(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut out = vec![];
        assert!(forward(&[1; 8][..], &mut out).is_err());
        assert!(out.is_empty());
        forward(&[9; FRAME][..], &mut out).unwrap();
        assert_eq!(out, [9; FRAME]);
    }
}

use ed25519_dalek::{Signature, VerifyingKey};
use std::net::TcpStream;
type Id = [u8; 32];
pub fn padded(ciphertext: &[u8]) -> Option<[u8; FRAME]> {
    if !(16..=FRAME - 2).contains(&ciphertext.len()) {
        return None;
    }
    let mut frame = [0; FRAME];
    frame[..2].copy_from_slice(&(ciphertext.len() as u16).to_be_bytes());
    frame[2..2 + ciphertext.len()].copy_from_slice(ciphertext);
    Some(frame)
}
pub struct Room {
    session: Id,
    peers: [Id; 2],
    tokens: [Id; 2],
    waiting: Option<(usize, TcpStream)>,
    consumed: bool,
}
/// Whether the other end of a waiting connection went away.
fn has_left(socket: &TcpStream) -> bool {
    if socket.set_nonblocking(true).is_err() {
        return true;
    }
    let left = match socket.peek(&mut [0]) {
        Ok(seen) => seen == 0,
        Err(error) => error.kind() != io::ErrorKind::WouldBlock,
    };
    socket.set_nonblocking(false).is_err() || left
}
impl Room {
    /// Lets the same two devices meet once more after their last connection ended.
    pub fn reopen(&mut self) {
        self.waiting = None;
        self.consumed = false;
    }
    pub fn new(session: Id, peers: [Id; 2], tokens: [Id; 2]) -> Option<Self> {
        (peers[0] != peers[1] && tokens[0] != tokens[1]).then_some(Self {
            session,
            peers,
            tokens,
            waiting: None,
            consumed: false,
        })
    }
    pub fn join(&mut self, socket: TcpStream) -> io::Result<Option<(TcpStream, TcpStream)>> {
        self.join_until(
            socket,
            std::time::Instant::now() + std::time::Duration::from_secs(10),
        )
    }
    pub fn join_until(
        &mut self,
        mut socket: TcpStream,
        deadline: std::time::Instant,
    ) -> io::Result<Option<(TcpStream, TcpStream)>> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let read = |socket: &mut TcpStream, mut buf: &mut [u8]| -> io::Result<()> {
            while !buf.is_empty() {
                let remaining = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .ok_or(io::ErrorKind::TimedOut)?;
                socket.set_read_timeout(Some(remaining.min(std::time::Duration::from_secs(10))))?;
                let n = socket.read(buf)?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                buf = &mut buf[n..]
            }
            Ok(())
        };
        let mut header = [0; 128];
        let mut proof = [0; 64];
        read(&mut socket, &mut header)?;
        read(&mut socket, &mut proof)?;
        let i = self
            .peers
            .iter()
            .position(|p| *p == header[32..64])
            .ok_or_else(denied)?;
        self.waiting.take_if(|(_, socket)| has_left(socket));
        if self.consumed
            || self.session != header[..32]
            || self.peers[1 - i] != header[64..96]
            || self.tokens[i] != header[96..]
            || self.waiting.as_ref().is_some_and(|(j, _)| *j == i)
        {
            return Err(denied());
        }
        VerifyingKey::from_bytes(&self.peers[i])
            .and_then(|k| {
                k.verify_strict(
                    &[b"zk-relay.v1".as_slice(), &header].concat(),
                    &Signature::from_bytes(&proof),
                )
            })
            .map_err(|_| denied())?;
        socket.set_read_timeout(None)?;
        if let Some((_, other)) = self.waiting.take() {
            self.consumed = true;
            Ok(Some((other, socket)))
        } else {
            self.waiting = Some((i, socket));
            Ok(None)
        }
    }
    pub fn serve(&mut self, listener: &std::net::TcpListener) -> io::Result<()> {
        for s in listener.incoming() {
            if let Ok(Some((a, b))) = self.join(s?) {
                return bridge(a, b);
            }
        }
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}
#[test]
fn authenticated_bridge() {
    use ed25519_dalek::{Signer, SigningKey};
    let keys = [
        SigningKey::from_bytes(&[1; 32]),
        SigningKey::from_bytes(&[2; 32]),
    ];
    let peers = keys.each_ref().map(|k| k.verifying_key().to_bytes());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut room = Room::new([3; 32], peers, [[4; 32], [5; 32]]).unwrap();
    let dial = |r: &mut Room, i: usize, session: u8, token: u8, signer: usize| {
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let data = [[session; 32], peers[i], peers[1 - i], [token; 32]].concat();
        let proof = keys[signer].sign(&[b"zk-relay.v1".as_slice(), &data].concat());
        client.write_all(&data).unwrap();
        client.write_all(&proof.to_bytes()).unwrap();
        (client, r.join(listener.accept().unwrap().0))
    };
    assert!(dial(&mut room, 0, 9, 4, 0).1.is_err());
    assert!(dial(&mut room, 0, 3, 9, 0).1.is_err());
    assert!(dial(&mut room, 0, 3, 4, 1).1.is_err());
    let (mut a, first) = dial(&mut room, 0, 3, 4, 0);
    assert!(first.unwrap().is_none());
    assert!(dial(&mut room, 0, 3, 4, 0).1.is_err());
    let (mut b, pair) = dial(&mut room, 1, 3, 5, 1);
    let (x, y) = pair.unwrap().unwrap();
    let handle = std::thread::spawn(move || bridge(x, y));
    {
        let (tx, rx, n) = (&mut a, &mut b, 6);
        let mut buf = [0; FRAME];
        tx.write_all(&padded(&[n; 42]).unwrap()).unwrap();
        rx.read_exact(&mut buf).unwrap();
        assert_eq!(buf, padded(&[n; 42]).unwrap());
        rx.write_all(&padded(&[7; 78]).unwrap()).unwrap();
        tx.read_exact(&mut buf).unwrap();
        assert_eq!(buf, padded(&[7; 78]).unwrap());
    }
    drop(a);
    drop(b);
    let _ = handle.join().unwrap();
}
/// The signature of a peer that still runs release 16.1.0, made by ed25519-dalek 2.2.
#[test]
fn a_peer_of_an_earlier_release_joins() {
    let earlier = "43bba4d3c06ba376fe2d514de87daa41a029aba642c2d225242ac42f7cb774fd4717b7e95ae0108841b7a4357b5eef84bfccee2b70693bada95a664905a7a406";
    let peers = [1, 2].map(|n| {
        ed25519_dalek::SigningKey::from_bytes(&[n; 32])
            .verifying_key()
            .to_bytes()
    });
    let proof: Vec<u8> = (0..earlier.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&earlier[at..at + 2], 16).unwrap())
        .collect();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut room = Room::new([3; 32], peers, [[4; 32], [5; 32]]).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .write_all(&[[3; 32], peers[0], peers[1], [4; 32]].concat())
        .unwrap();
    client.write_all(&proof).unwrap();
    assert!(room.join(listener.accept().unwrap().0).unwrap().is_none());
}
