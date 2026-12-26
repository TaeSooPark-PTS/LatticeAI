use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305};
use ed25519_dalek::{Signer, SigningKey};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Command, Stdio},
    time::Duration,
};
use zk_relay::{padded, FRAME};
#[test]
fn encrypted_room() -> Result<(), Box<dyn std::error::Error>> {
    let keys = [
        SigningKey::from_bytes(&[1; 32]),
        SigningKey::from_bytes(&[2; 32]),
    ];
    let peers = keys.each_ref().map(|k| k.verifying_key().to_bytes());
    let session = [3u8; 32];
    let tokens = [[4u8; 32], [5; 32]];
    let config = serde_json::json!({"listen":"127.0.0.1:0","session":session,"peers":peers,"tokens":tokens,"timeout_seconds":3,"max_connections":3});
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("relay.json");
    std::fs::write(&file, config.to_string())?;
    let mut server = Command::new(env!("CARGO_BIN_EXE_zk-relay"))
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut address = String::new();
    BufReader::new(server.stdout.take().ok_or("stdout")?).read_line(&mut address)?;
    let dial = |i: usize, signer: usize| -> std::io::Result<TcpStream> {
        let mut stream = TcpStream::connect(address.trim())?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let header = [session, peers[i], peers[1 - i], tokens[i]].concat();
        let sig = keys[signer].sign(&[b"zk-relay.v1".as_slice(), &header].concat());
        stream.write_all(&header)?;
        stream.write_all(&sig.to_bytes())?;
        Ok(stream)
    };
    let mut denied = dial(0, 1)?;
    assert_eq!(denied.read(&mut [0])?, 0);
    let mut a = dial(0, 0)?;
    let mut b = dial(1, 1)?;
    let cipher = XChaCha20Poly1305::new(&[7; 32].into());
    for i in 0..2 {
        let (tx, rx) = if i == 0 {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        let nonce = [i as u8; 24];
        let plain = "비공개 회의록".as_bytes();
        let encrypted = cipher
            .encrypt(&nonce.into(), plain)
            .map_err(|_| "encrypt")?;
        let frame = padded(&encrypted).ok_or("frame")?;
        tx.write_all(&frame)?;
        let mut buf = [0; FRAME];
        rx.read_exact(&mut buf)?;
        assert_eq!(buf, frame);
        assert!(!buf.windows(plain.len()).any(|w| w == plain));
        assert_eq!(
            cipher
                .decrypt(&nonce.into(), &buf[2..2 + encrypted.len()])
                .map_err(|_| "decrypt")?,
            plain
        );
    }
    drop(a);
    drop(b);
    assert!(server.wait()?.success());
    Ok(())
}

#[test]
fn a_room_that_stays_open_serves_the_same_devices_again() -> Result<(), Box<dyn std::error::Error>>
{
    let keys = [
        SigningKey::from_bytes(&[1; 32]),
        SigningKey::from_bytes(&[2; 32]),
    ];
    let peers = keys.each_ref().map(|k| k.verifying_key().to_bytes());
    let session = [3u8; 32];
    let tokens = [[4u8; 32], [5; 32]];
    let config = serde_json::json!({"listen":"127.0.0.1:0","session":session,"peers":peers,"tokens":tokens,"timeout_seconds":5,"max_connections":8,"stay_open_seconds":60});
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("relay.json");
    std::fs::write(&file, config.to_string())?;
    let mut server = Command::new(env!("CARGO_BIN_EXE_zk-relay"))
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut address = String::new();
    BufReader::new(server.stdout.take().ok_or("stdout")?).read_line(&mut address)?;
    let dial = |i: usize| -> std::io::Result<TcpStream> {
        let mut stream = TcpStream::connect(address.trim())?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let header = [session, peers[i], peers[1 - i], tokens[i]].concat();
        let sig = keys[i].sign(&[b"zk-relay.v1".as_slice(), &header].concat());
        stream.write_all(&header)?;
        stream.write_all(&sig.to_bytes())?;
        Ok(stream)
    };
    for round in 0..3u8 {
        let gone = dial(0)?;
        std::thread::sleep(Duration::from_millis(100));
        drop(gone);
        let (mut a, mut b) = (dial(0)?, dial(1)?);
        a.write_all(&[round; FRAME])?;
        let mut got = [9; FRAME];
        b.read_exact(&mut got)?;
        assert_eq!(got, [round; FRAME]);
    }
    server.kill()?;
    server.wait()?;
    Ok(())
}
