//! What a client says before the content of a mail connection.

use std::fmt;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Duplex, StreamProtocol};
use crate::fault::{Fault, FaultKind};

const LONGEST_LINE: usize = 8 * 1024;
const MOST_LINES: usize = 200;

/// A name and a password for one address.
pub(crate) struct SignIn {
    pub(crate) user: String,
    pub(crate) password: String,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SignIn")
    }
}

impl SignIn {
    fn plain(&self) -> String {
        STANDARD.encode(format!("\0{}\0{}", self.user, self.password))
    }
}

fn protocol(detail: &str) -> Fault {
    Fault::new(FaultKind::Connect, detail)
}

/// Reads one line and nothing behind it, because what follows may be for someone else.
async fn line(stream: &mut impl Duplex) -> Result<String, Fault> {
    let mut line = Vec::new();
    loop {
        let byte = stream
            .read_u8()
            .await
            .map_err(|error| Fault::new(FaultKind::Connect, error.to_string()))?;
        match byte {
            b'\n' => break,
            _ if line.len() >= LONGEST_LINE => return Err(protocol("the server sent a long line")),
            byte => line.push(byte),
        }
    }
    Ok(String::from_utf8_lossy(&line).trim_end().to_owned())
}

async fn say(stream: &mut impl Duplex, text: &str) -> Result<(), Fault> {
    let failed = |error: std::io::Error| Fault::new(FaultKind::Connect, error.to_string());
    stream
        .write_all(format!("{text}\r\n").as_bytes())
        .await
        .map_err(failed)?;
    stream.flush().await.map_err(failed)
}

/// The code of an answer and its lines.
async fn reply(stream: &mut impl Duplex) -> Result<(u16, Vec<String>), Fault> {
    let mut lines = Vec::new();
    while lines.len() < MOST_LINES {
        let line = line(stream).await?;
        let unknown = || protocol("the server does not speak SMTP");
        let code: u16 = line
            .get(..3)
            .and_then(|code| code.parse().ok())
            .ok_or_else(unknown)?;
        lines.push(line.get(4..).unwrap_or_default().to_ascii_uppercase());
        if line.as_bytes().get(3) != Some(&b'-') {
            return Ok((code, lines));
        }
    }
    Err(protocol("the server sent too many lines"))
}

/// Waits for the end of an IMAP command and returns the lines before it, in capitals.
async fn tagged(stream: &mut impl Duplex, tag: &str) -> Result<(bool, Vec<String>), Fault> {
    let mut lines = Vec::new();
    while lines.len() < MOST_LINES {
        let line = line(stream).await?.to_ascii_uppercase();
        if let Some(end) = line
            .strip_prefix(tag)
            .and_then(|rest| rest.strip_prefix(' '))
        {
            return Ok((end.starts_with("OK"), lines));
        }
        lines.push(line);
    }
    Err(protocol("the server sent too many lines"))
}

async fn greeted(stream: &mut impl Duplex, protocol_spoken: StreamProtocol) -> Result<(), Fault> {
    let welcome = match protocol_spoken {
        StreamProtocol::Imap => line(stream).await?.to_ascii_uppercase().starts_with("* OK"),
        StreamProtocol::Smtp => reply(stream).await?.0 == 220,
        StreamProtocol::Tls | StreamProtocol::Mqtt => true,
    };
    welcome
        .then_some(())
        .ok_or_else(|| protocol("the server did not greet"))
}

async fn hello(stream: &mut impl Duplex) -> Result<Vec<String>, Fault> {
    say(stream, "EHLO [127.0.0.1]").await?;
    match reply(stream).await? {
        (250, offers) => Ok(offers),
        _ => Err(protocol("the server refused the greeting")),
    }
}

/// Asks a server in plain text to go on encrypted.
pub(super) async fn start_tls(
    stream: &mut impl Duplex,
    spoken: StreamProtocol,
) -> Result<(), Fault> {
    greeted(stream, spoken).await?;
    let ready = if spoken == StreamProtocol::Imap {
        say(stream, "L0 STARTTLS").await?;
        tagged(stream, "L0").await?.0
    } else {
        hello(stream).await?;
        say(stream, "STARTTLS").await?;
        reply(stream).await?.0 == 220
    };
    ready
        .then_some(())
        .ok_or_else(|| protocol("the server offers no encryption"))
}

/// Goes from the first byte to the point where content may follow.
pub(super) async fn begin(
    stream: &mut impl Duplex,
    spoken: StreamProtocol,
    sign_in: Option<&SignIn>,
    greets: bool,
) -> Result<(), Fault> {
    if greets {
        greeted(stream, spoken).await?;
    }
    let accepted = match (spoken, sign_in) {
        (StreamProtocol::Imap, Some(sign_in)) => imap(stream, sign_in).await?,
        (StreamProtocol::Smtp, sign_in) => {
            let offers = hello(stream).await?;
            match sign_in {
                Some(sign_in) => smtp(stream, &offers, sign_in).await?,
                None => true,
            }
        }
        (StreamProtocol::Tls, Some(_)) => {
            return Err(Fault::new(
                FaultKind::Credential,
                "a plain stream has no sign-in",
            ));
        }
        _ => true,
    };
    accepted
        .then_some(())
        .ok_or_else(|| Fault::new(FaultKind::Credential, "the server refused the sign-in"))
}

async fn imap(stream: &mut impl Duplex, sign_in: &SignIn) -> Result<bool, Fault> {
    say(stream, "L1 CAPABILITY").await?;
    let (_, offers) = tagged(stream, "L1").await?;
    if offers
        .iter()
        .any(|line| line.split(' ').any(|offer| offer == "AUTH=PLAIN"))
    {
        say(stream, "L2 AUTHENTICATE PLAIN").await?;
        if !line(stream).await?.starts_with('+') {
            return Ok(false);
        }
        say(stream, &sign_in.plain()).await?;
    } else {
        let quoted = |text: &str| {
            let plain = text.bytes().all(|byte| (b' '..=b'~').contains(&byte));
            plain.then(|| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")))
        };
        let (Some(user), Some(password)) = (quoted(&sign_in.user), quoted(&sign_in.password))
        else {
            return Err(Fault::new(
                FaultKind::Credential,
                "this server takes only plain letters in a password",
            ));
        };
        say(stream, &format!("L2 LOGIN {user} {password}")).await?;
    }
    Ok(tagged(stream, "L2").await?.0)
}

async fn smtp(
    stream: &mut impl Duplex,
    offers: &[String],
    sign_in: &SignIn,
) -> Result<bool, Fault> {
    let methods: Vec<&str> = offers
        .iter()
        .filter_map(|offer| offer.strip_prefix("AUTH "))
        .flat_map(str::split_whitespace)
        .collect();
    if methods.contains(&"PLAIN") {
        say(stream, &format!("AUTH PLAIN {}", sign_in.plain())).await?;
    } else if methods.contains(&"LOGIN") {
        say(stream, "AUTH LOGIN").await?;
        for part in [&sign_in.user, &sign_in.password] {
            if reply(stream).await?.0 != 334 {
                return Ok(false);
            }
            say(stream, &STANDARD.encode(part)).await?;
        }
    } else {
        return Err(Fault::new(
            FaultKind::Credential,
            "the server offers no sign-in with a password",
        ));
    }
    Ok(reply(stream).await?.0 == 235)
}
