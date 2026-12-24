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
