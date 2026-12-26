use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};
#[test]
fn local_report() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        for status in [207, 412, 401] {
            let (mut socket, _) = listener.accept()?;
            let mut text = String::new();
            socket.read_to_string(&mut text)?;
            assert!(text.starts_with("REPORT /calendar HTTP/1.1"));
            assert!(text.contains("<d:getetag/>"));
            if status == 412 {
                assert!(text.contains("If-Match: \"old\""))
            }
            let body="<calendar-data>BEGIN:VEVENT\nUID:a\nDTSTART:20270101T001500Z\nDURATION:PT1H\nEND:VEVENT</calendar-data>";
            write!(
                socket,
                "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
        }
        Ok(())
    });
    for expected in [
        None,
        Some(lattice_pack_sdk::ErrorCode::Conflict),
        Some(lattice_pack_sdk::ErrorCode::Denied),
    ] {
        let req = report_request(&format!("http://{addr}/calendar"), Some("\"old\""))?;
        let mut stream = TcpStream::connect(addr)?;
        let body = req.body.ok_or("missing report")?.0;
        write!(
            stream,
            "{} /calendar HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n",
            req.method,
            body.len()
        )?;
        for (k, v) in req.headers {
            write!(stream, "{k}: {v}\r\n")?
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(&body)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        let (head, data) = response.split_once("\r\n\r\n").ok_or("http")?;
        let result = parse_report(head[9..12].parse()?, data.as_bytes());
        if let Some(code) = expected {
            assert_eq!(result.err().ok_or("success")?.code, code)
        } else {
            assert_eq!(result?.events.len(), 1)
        }
    }
    server.join().map_err(|_| "mock server")??;
    Ok(())
}
