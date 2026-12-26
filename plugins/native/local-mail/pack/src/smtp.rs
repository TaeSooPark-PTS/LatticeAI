//! Writes one mail and hands it to the server.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult, StreamProtocol};

use crate::account::{digest, Account};
use crate::wire::Wire;

/// A mail to send. Hidden recipients are only named to the server.
#[derive(Debug, Clone, Default)]
pub struct Letter {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    pub references: Vec<String>,
}

impl Letter {
    pub fn recipients(&self) -> impl Iterator<Item = &String> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

/// A header text. Other letters than ASCII become encoded words.
fn words(text: &str) -> String {
    let plain = text.len() <= 60 && text.bytes().all(|byte| (b' '..=b'~').contains(&byte));
    if plain && !text.contains("=?") {
        return text.into();
    }
    let mut parts = vec![String::new()];
    for letter in text.chars() {
        let last = parts.len() - 1;
        if parts[last].len() + letter.len_utf8() > 42 {
            parts.push(letter.into());
        } else {
            parts[last].push(letter);
        }
    }
    let encoded = parts
        .iter()
        .map(|part| format!("=?utf-8?B?{}?=", STANDARD.encode(part)));
    encoded.collect::<Vec<_>>().join("\r\n ")
}

/// A moment as mails write it, in UTC.
fn date(now_ms: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let seconds = now_ms / 1_000;
    let days = seconds / 86_400;
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = (shifted_month + 2) % 12;
    let year = year_of_era + era * 400 + u64::from(month < 2);
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} +0000",
        DAYS[(days % 7) as usize],
        MONTHS[month as usize],
        seconds / 3_600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The mail as it is sent, and its id.
pub fn compose(account: &Account, letter: &Letter, now_ms: u64, seed: u64) -> (String, String) {
    let host = account.address.rsplit('@').next().unwrap_or("localhost");
    let unique = digest(&[
        &now_ms.to_string(),
        &seed.to_string(),
        &letter.subject,
        &letter.text,
    ]);
    let id = format!("{}@{host}", &unique[..32]);
    let mut lines = vec![
        format!("Date: {}", date(now_ms)),
        format!("Message-ID: <{id}>"),
    ];
    lines.push(match &account.sender {
        Some(name) => format!(
            "From: =?utf-8?B?{}?=\r\n <{}>",
            STANDARD.encode(name),
            account.address
        ),
        None => format!("From: {}", account.address),
    });
    for (name, list) in [("To", &letter.to), ("Cc", &letter.cc)] {
        if !list.is_empty() {
            lines.push(format!("{name}: {}", list.join(",\r\n ")));
        }
    }
    lines.push(format!("Subject: {}", words(&letter.subject)));
    if let Some(last) = letter.references.last() {
        lines.push(format!("In-Reply-To: <{last}>"));
        let all: Vec<String> = letter
            .references
            .iter()
            .map(|id| format!("<{id}>"))
            .collect();
        lines.push(format!("References: {}", all.join("\r\n ")));
    }
    lines.push("MIME-Version: 1.0".into());
    lines.push("Content-Type: text/plain; charset=utf-8".into());
    lines.push("Content-Transfer-Encoding: base64".into());
    lines.push(String::new());
    let text = letter.text.replace("\r\n", "\n").replace('\n', "\r\n");
    let body = STANDARD.encode(text);
    let mut rest = body.as_str();
    while !rest.is_empty() {
        let (line, after) = rest.split_at(rest.len().min(76));
        lines.push(line.into());
        rest = after;
    }
    (lines.join("\r\n") + "\r\n", id)
}

fn answer(wire: &mut Wire<'_>) -> PackResult<(u16, String)> {
    loop {
        let line = wire.line()?;
        let line = String::from_utf8_lossy(&line).into_owned();
        let code = line.get(..3).and_then(|code| code.parse().ok());
        let code: u16 = code.ok_or_else(|| {
            PackError::new(
                ErrorCode::Unavailable,
                "the mail server answered in an unknown way",
            )
        })?;
        if line.as_bytes().get(3) != Some(&b'-') {
            let reason = line.chars().take(200).filter(|c| !c.is_control()).collect();
            return Ok((code, reason));
        }
    }
}

fn ask(wire: &mut Wire<'_>, command: &str, wanted: u16) -> PackResult<()> {
    wire.write(format!("{command}\r\n").as_bytes())?;
    let (code, reason) = answer(wire)?;
    if code / 10 == wanted / 10 {
        Ok(())
    } else {
        let _ = wire.write(b"QUIT\r\n");
        Err(PackError::new(
            ErrorCode::Denied,
            format!("the mail server refused, and nothing was sent: {reason}"),
        ))
    }
}

/// Sends a mail once to all recipients, or to none.
pub fn send(host: &dyn Host, account: &Account, letter: &Letter, mail: &str) -> PackResult<()> {
    let mut wire = Wire::open(host, StreamProtocol::Smtp, &account.smtp, account)?;
    ask(&mut wire, &format!("MAIL FROM:<{}>", account.address), 250)?;
    for recipient in letter.recipients() {
        ask(&mut wire, &format!("RCPT TO:<{recipient}>"), 250)?;
    }
    ask(&mut wire, "DATA", 354)?;
    let unknown = |error: PackError| {
        let message = format!("nobody knows whether the mail was sent: {}", error.message);
        PackError::new(error.code, message)
    };
    wire.write(format!("{mail}.\r\n").as_bytes())
        .map_err(unknown)?;
    let (code, reason) = answer(&mut wire).map_err(unknown)?;
    let _ = wire.write(b"QUIT\r\n");
    if code / 100 == 2 {
        Ok(())
    } else {
        Err(PackError::new(
            ErrorCode::Denied,
            format!("the mail server refused the mail: {reason}"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right() {
        assert_eq!(date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(date(1_709_210_096_000), "Thu, 29 Feb 2024 12:34:56 +0000");
        assert_eq!(date(1_798_761_600_000), "Fri, 01 Jan 2027 00:00:00 +0000");
    }

    #[test]
    fn subjects_keep_their_letters() {
        assert_eq!(words("Hello"), "Hello");
        let long = words(&"회의 일정 안내 ".repeat(10));
        assert!(long.split("\r\n ").count() > 3);
        assert!(long.split("\r\n ").all(|word| word.len() <= 75));
    }
}
