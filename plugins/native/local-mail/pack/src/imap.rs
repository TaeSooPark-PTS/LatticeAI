//! The part of IMAP4rev1 that reading, moving and deleting mails needs.

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine;
use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult, StreamProtocol};

use crate::account::Account;
use crate::wire::Wire;

/// Bytes that are read of one mail.
pub const MAX_MAIL: usize = 2 * 1024 * 1024;

/// A folder that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Folder {
    /// Numbers of mails stay the same as long as this does.
    pub validity: u32,
}

/// One answer: lines, each with the bytes that follow it.
type Answer = Vec<(Vec<u8>, Option<Vec<u8>>)>;

pub struct Imap<'a> {
    wire: Wire<'a>,
    next: u32,
}

fn strange() -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        "the mail server answered in an unknown way",
    )
}

/// A folder name in the modified UTF-7 of IMAP, with quotes.
pub fn folder_name(name: &str) -> String {
    let mut out = String::from("\"");
    let mut wide: Vec<u8> = Vec::new();
    let flush = |wide: &mut Vec<u8>, out: &mut String| {
        if !wide.is_empty() {
            out.push('&');
            out.push_str(&STANDARD_NO_PAD.encode(&wide).replace('/', ","));
            out.push('-');
            wide.clear();
        }
    };
    for letter in name.chars() {
        if (' '..='~').contains(&letter) {
            flush(&mut wide, &mut out);
            match letter {
                '&' => out.push_str("&-"),
                '"' | '\\' => out.extend(['\\', letter]),
                _ => out.push(letter),
            }
        } else {
            let mut units = [0; 2];
            for unit in letter.encode_utf16(&mut units) {
                wide.extend_from_slice(&unit.to_be_bytes());
            }
        }
    }
    flush(&mut wide, &mut out);
    out.push('"');
    out
}

/// The bytes that a line announces with `{12}` at its end.
fn announced(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"}")?;
    let start = line.iter().rposition(|byte| *byte == b'{')?;
    std::str::from_utf8(&line[start + 1..]).ok()?.parse().ok()
}

fn number_after(line: &str, word: &str) -> Option<u32> {
    let rest = &line[line.find(word)? + word.len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

impl<'a> Imap<'a> {
    pub fn open(host: &'a dyn Host, account: &Account) -> PackResult<Self> {
        let wire = Wire::open(host, StreamProtocol::Imap, &account.imap, account)?;
        Ok(Self { wire, next: 0 })
    }

    fn ask(&mut self, command: &str) -> PackResult<Answer> {
        self.next += 1;
        let tag = format!("L{}", self.next);
        self.wire.write(format!("{tag} {command}\r\n").as_bytes())?;
        let mut answer = Vec::new();
        loop {
            let line = self.wire.line()?;
            if let Some(length) = announced(&line) {
                let bytes = self.wire.exact(length)?;
                answer.push((line, Some(bytes)));
                continue;
            }
            // WHY: the rest of a line after counted bytes is never a new answer, whatever it says.
            let continued = answer
                .last()
                .is_some_and(|(_, bytes): &(_, Option<Vec<u8>>)| bytes.is_some());
            let text = String::from_utf8_lossy(&line).into_owned();
            let ended = text
                .strip_prefix(&tag)
                .and_then(|rest| rest.strip_prefix(' '));
            let Some(ended) = ended.filter(|_| !continued) else {
                answer.push((line, None));
                continue;
            };
            let word = ended.split(' ').next().unwrap_or("").to_ascii_uppercase();
            let reason: String = ended
                .chars()
                .take(200)
                .filter(|c| !c.is_control())
                .collect();
            return match word.as_str() {
                "OK" => Ok(answer),
                "NO" => Err(PackError::new(
                    ErrorCode::NotFound,
                    format!("the mail server refused: {reason}"),
                )),
                _ => Err(strange()),
            };
        }
    }

    fn lines(answer: &Answer) -> impl Iterator<Item = String> + '_ {
        let text = |(line, _): &(Vec<u8>, _)| String::from_utf8_lossy(line).into_owned();
        answer.iter().map(text)
    }

    fn select(&mut self, command: &str, name: &str) -> PackResult<Folder> {
        let answer = self.ask(&format!("{command} {}", folder_name(name)))?;
        let validity = Self::lines(&answer).find_map(|line| {
            let known = line.starts_with("* OK");
            known.then(|| number_after(&line.to_ascii_uppercase(), "[UIDVALIDITY "))?
        });
        let validity = validity.ok_or_else(strange)?;
        Ok(Folder { validity })
    }

    /// Opens a folder in a way that cannot change it, not even mark a mail as read.
    pub fn look(&mut self, name: &str) -> PackResult<Folder> {
        self.select("EXAMINE", name)
    }

    pub fn change(&mut self, name: &str) -> PackResult<Folder> {
        self.select("SELECT", name)
    }

    /// Whether the server knows all of these extensions.
    pub fn can(&mut self, words: &[&str]) -> PackResult<bool> {
        let answer = self.ask("CAPABILITY")?;
        let known: Vec<String> = Self::lines(&answer)
            .filter(|line| line.to_ascii_uppercase().starts_with("* CAPABILITY "))
            .flat_map(|line| {
                let words = line.split(' ').map(str::to_ascii_uppercase);
                words.collect::<Vec<_>>()
            })
            .collect();
        Ok(words
            .iter()
            .all(|word| known.iter().any(|known| known == word)))
    }

    /// Numbers of all mails in the open folder, in rising order.
    pub fn numbers(&mut self) -> PackResult<Vec<u32>> {
        let answer = self.ask("UID SEARCH ALL")?;
        let mut numbers: Vec<u32> = Self::lines(&answer)
            .filter(|line| line.to_ascii_uppercase().starts_with("* SEARCH"))
            .flat_map(|line| {
                let words = line.split(' ').skip(2);
                words
                    .filter_map(|word| word.parse().ok())
                    .collect::<Vec<_>>()
            })
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        Ok(numbers)
    }

    /// The beginning of a mail, or none if it is gone. The second value tells whether it is all.
    pub fn mail(&mut self, number: u32) -> PackResult<Option<(Vec<u8>, bool)>> {
        let answer = self.ask(&format!(
            "UID FETCH {number} (UID BODY.PEEK[]<0.{MAX_MAIL}>)"
        ))?;
        for (place, (line, bytes)) in answer.iter().enumerate() {
            let Some(bytes) = bytes else {
                continue;
            };
            let before = String::from_utf8_lossy(line).to_ascii_uppercase();
            let after = answer
                .get(place + 1)
                .map(|(line, _)| String::from_utf8_lossy(line));
            let after = after.unwrap_or_default().to_ascii_uppercase();
            let given = number_after(&before, "UID ").or_else(|| number_after(&after, "UID "));
            if before.contains(" FETCH ") && before.contains("BODY[]") && given == Some(number) {
                return Ok(Some((bytes.clone(), bytes.len() < MAX_MAIL)));
            }
        }
        Ok(None)
    }

    pub fn move_to(&mut self, numbers: &[u32], folder: &str) -> PackResult<()> {
        let command = format!("UID MOVE {} {}", list(numbers), folder_name(folder));
        self.ask(&command).map(drop)
    }

    /// Deletes exactly these mails for good.
    pub fn delete(&mut self, numbers: &[u32]) -> PackResult<()> {
        let list = list(numbers);
        self.ask(&format!("UID STORE {list} +FLAGS.SILENT (\\Deleted)"))?;
        self.ask(&format!("UID EXPUNGE {list}")).map(drop)
    }
}

fn list(numbers: &[u32]) -> String {
    let numbers: Vec<String> = numbers.iter().map(u32::to_string).collect();
    numbers.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_have_the_form_of_imap() {
        assert_eq!(folder_name("INBOX"), "\"INBOX\"");
        assert_eq!(folder_name("받은 편지함"), "\"&vBvHQA- &07jJwNVo-\"");
        assert_eq!(
            folder_name("a&b\"\r\nL9 DELETE x"),
            "\"a&-b\\\"&AA0ACg-L9 DELETE x\""
        );
    }

    #[test]
    fn counted_bytes_are_announced_at_the_end() {
        assert_eq!(announced(b"* 1 FETCH (UID 2 BODY[]<0> {12}"), Some(12));
        assert_eq!(announced(b"* 1 FETCH {12} "), None);
        assert_eq!(announced(b"{-1}"), None);
    }
}
