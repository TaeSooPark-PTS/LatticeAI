//! Reads a mail into plain text. Everything in it was written by somebody else, so it is only ever
//! handed on as marked data, without the parts that a person would not see.

use lattice_pack_sdk::{PackError, PackResult};
use mail_parser::decoders::html::html_to_text;
use mail_parser::{MessageParser, PartKind};
use serde::{Deserialize, Serialize};
use url::Url;

const MAX_TEXT: usize = 100_000;
const MAX_LINKS: usize = 100;
const MAX_NAMES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub to: String,
    pub shown: String,
    /// The shown text names another site than the one it leads to.
    pub differs: bool,
}

/// Things about a mail that a reader should know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sign {
    /// Text that the mail hides from people. It was left out.
    HiddenText,
    /// Characters that cannot be seen or that turn the direction of text. They were left out.
    InvisibleCharacters,
    /// The name of the sender shows another mail address.
    NameShowsOtherAddress,
    /// Answers go to another address than the one of the sender.
    AnswersGoElsewhere,
    /// A link names another site than the one it leads to.
    LinkDiffers,
    /// The mail is longer than what was read.
    Shortened,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    pub message_id: String,
    /// Messages that this one answers, oldest first.
    pub references: Vec<String>,
    pub from: Vec<Person>,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub subject: String,
    pub sent_ms: i64,
    pub text: String,
    pub links: Vec<Link>,
    pub attachments: Vec<String>,
    pub signs: Vec<Sign>,
}

/// Characters that people do not see but programs read.
fn invisible(letter: char) -> bool {
    matches!(u32::from(letter),
        0x00ad | 0x061c | 0x180e | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064
        | 0x2066..=0x206f | 0xfeff | 0xfff9..=0xfffb | 0xe0000..=0xe0fff)
        || (letter.is_control() && !matches!(letter, '\n' | '\t'))
}

/// Text as people see it.
fn visible(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    text.chars().filter(|letter| !invisible(*letter)).collect()
}

struct Tag<'a> {
    name: String,
    closes: bool,
    rest: &'a str,
}

/// Reads the tag at the beginning of a text and gives the length of it.
fn tag(text: &str) -> (Tag<'_>, usize) {
    let mut quote = None;
    let mut end = text.len();
    for (at, letter) in text.char_indices().skip(1) {
        match (quote, letter) {
            (None, '>') => {
                end = at + 1;
                break;
            }
            (None, '"' | '\'') if text[..at].trim_end().ends_with('=') => quote = Some(letter),
            (Some(open), _) if open == letter => quote = None,
            _ => {}
        }
    }
    let inner = text[1..end].trim_end_matches('>');
    let closes = inner.starts_with('/');
    let inner = inner.trim_start_matches('/');
    let length = inner
        .find(|letter: char| letter.is_whitespace() || letter == '/')
        .unwrap_or(inner.len());
    let tag = Tag {
        name: inner[..length].to_ascii_lowercase(),
        closes,
        rest: &inner[length..],
    };
    (tag, end)
}

/// The value of an attribute.
fn attribute(rest: &str, name: &str) -> Option<String> {
    let lower = rest.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let start = from + found;
        from = start + name.len();
        let before = lower[..start].chars().next_back();
        let after = rest[from..].trim_start();
        let begins = before.is_some_and(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '/'));
        let Some(value) = after.strip_prefix('=').filter(|_| begins) else {
            let bare =
                after.is_empty() || !after.starts_with(|c: char| c.is_alphanumeric() || c == '-');
            if begins && bare && name == "hidden" {
                return Some(String::new());
            }
            continue;
        };
        let value = value.trim_start();
        let quoted = |quote| {
            value
                .strip_prefix(quote)
                .and_then(|value| value.split(quote).next())
        };
        let plain = || value.split(char::is_whitespace).next().unwrap_or("");
        return Some(
            quoted('"')
                .or_else(|| quoted('\''))
                .unwrap_or_else(plain)
                .into(),
        );
    }
    None
}

fn hides(tag: &Tag<'_>) -> bool {
    let style = html_to_text(&attribute(tag.rest, "style").unwrap_or_default());
    let style: String = style.to_lowercase().split_whitespace().collect();
    let zero = |name: &str| {
        style.split(';').any(|rule| {
            rule.strip_prefix(name)
                .and_then(|value| value.strip_prefix(':'))
                .is_some_and(|value| {
                    let value = value.trim_end_matches("!important");
                    let number = value.trim_end_matches(|c: char| c.is_alphabetic() || c == '%');
                    number
                        .parse::<f64>()
                        .is_ok_and(|number| number.abs() < 0.02)
                })
        })
    };
    attribute(tag.rest, "hidden").is_some()
        || ["display:none", "visibility:hidden", "mso-hide:all"]
            .iter()
            .any(|rule| style.contains(rule))
        || ["font-size", "opacity", "max-height", "max-width"]
            .iter()
            .any(|name| zero(name))
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const NEVER_SHOWN: [&str; 5] = ["head", "script", "style", "template", "title"];

/// The host that a text names, if it looks like an address of a page.
fn named_host(text: &str) -> Option<String> {
    let text = text.trim();
    if text.contains(char::is_whitespace) || !text.contains('.') || text.contains('@') {
        return None;
    }
    let full = if text.contains("://") {
        text.into()
    } else {
        format!("https://{text}")
    };
    let host = Url::parse(&full).ok()?.host_str()?.to_ascii_lowercase();
    let last = host.rsplit('.').next()?;
    let site = last.len() >= 2
        && last
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    (site && host.contains('.')).then(|| host.trim_start_matches("www.").into())
}

fn link(to: &str, shown: &str) -> Option<Link> {
    let to = html_to_text(to).trim().to_owned();
    let url = Url::parse(&to).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        return None;
    }
    let shown = visible(&html_to_text(shown)).trim().to_owned();
    let target = url
        .host_str()
        .map(|host| host.trim_start_matches("www.").to_owned());
    let differs = named_host(&shown).is_some_and(|named| Some(named) != target);
    Some(Link {
        to: visible(url.as_str()),
        shown: shown.chars().take(500).collect(),
        differs,
    })
}

/// Text of a page without what it hides, and its links.
pub fn page(html: &str) -> (String, Vec<Link>, bool) {
    let mut seen = String::with_capacity(html.len());
    let mut links = Vec::new();
    let mut hidden = false;
    let mut skipped: Option<(String, usize)> = None;
    let mut open: Option<(String, usize)> = None;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        if skipped.is_none() {
            seen.push_str(&rest[..start]);
        }
        rest = &rest[start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        if !rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
        {
            if skipped.is_none() {
                seen.push_str("&lt;");
            }
            rest = &rest[1..];
            continue;
        }
        let (tag, length) = tag(rest);
        let whole = &rest[..length];
        rest = &rest[length..];
        if let Some((name, depth)) = &mut skipped {
            if *name == tag.name {
                *depth = if tag.closes { *depth - 1 } else { *depth + 1 };
            }
            if *depth == 0 {
                skipped = None;
            }
            continue;
        }
        let never = NEVER_SHOWN.contains(&tag.name.as_str());
        if !tag.closes && (never || hides(&tag)) {
            hidden |= !never && !VOID.contains(&tag.name.as_str());
            if !VOID.contains(&tag.name.as_str()) {
                skipped = Some((tag.name, 1));
            }
            continue;
        }
        if tag.name == "a" {
            if let Some((to, from)) = open.take() {
                links.extend(link(&to, &seen[from..]));
            }
            if !tag.closes {
                open = attribute(tag.rest, "href").map(|to| (to, seen.len()));
            }
        }
        seen.push_str(whole);
    }
    if skipped.is_none() {
        seen.push_str(rest);
    }
    links.truncate(MAX_LINKS);
    (html_to_text(&seen), links, hidden)
}

fn people(list: Option<mail_parser::AddressList<'_>>) -> Vec<Person> {
    let Some(list) = list else {
        return Vec::new();
    };
    let person = |mailbox: mail_parser::Mailbox<'_>| {
        Some(Person {
            name: mailbox.name().map(visible),
            address: visible(mailbox.address()?).to_ascii_lowercase(),
        })
    };
    list.mailboxes()
        .take(MAX_NAMES)
        .filter_map(person)
        .collect()
}

/// Reads a mail as it came from the server.
pub fn read(raw: &[u8], whole: bool) -> PackResult<Mail> {
    let parsed = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| PackError::invalid("this is not a mail"))?;
    let mut signs = Vec::new();
    let mut texts = Vec::new();
    let mut links = Vec::new();
    // WHY: people see the page part of a mail, so a different plain part must not be used instead.
    for part in parsed.html_body() {
        let Some(text) = part.text() else {
            continue;
        };
        if matches!(part.kind(), PartKind::Html) {
            let (text, found, hidden) = page(&text);
            if hidden && !signs.contains(&Sign::HiddenText) {
                signs.push(Sign::HiddenText);
            }
            links.extend(found);
            texts.push(text);
        } else {
            texts.push(text.into_owned());
        }
    }
    let joined = texts.join("\n");
    let mut text = visible(&joined);
    let subject = parsed.subject().unwrap_or("");
    if joined
        .chars()
        .chain(subject.chars())
        .any(|letter| letter != '\r' && invisible(letter))
    {
        signs.push(Sign::InvisibleCharacters);
    }
    let from = people(parsed.from());
    let shows_other = from.iter().any(|person| {
        person.name.as_deref().is_some_and(|name| {
            name.split(|c: char| c.is_whitespace() || "<>()\"',".contains(c))
                .any(|word| {
                    word.contains('@')
                        && word.contains('.')
                        && !word.eq_ignore_ascii_case(&person.address)
                })
        })
    });
    if shows_other {
        signs.push(Sign::NameShowsOtherAddress);
    }
    let answers = people(parsed.reply_to());
    if answers
        .iter()
        .any(|person| from.iter().all(|from| from.address != person.address))
    {
        signs.push(Sign::AnswersGoElsewhere);
    }
    if links.iter().any(|link| link.differs) {
        signs.push(Sign::LinkDiffers);
    }
    if text.len() > MAX_TEXT || !whole {
        let cut = (0..=MAX_TEXT.min(text.len()))
            .rev()
            .find(|at| text.is_char_boundary(*at));
        text.truncate(cut.unwrap_or(0));
        signs.push(Sign::Shortened);
    }
    let mut references: Vec<String> = Vec::new();
    for list in [parsed.references(), parsed.in_reply_to()]
        .into_iter()
        .flatten()
    {
        for id in list.iter().take(MAX_NAMES) {
            if !references.iter().any(|known| known == id) {
                references.push(id.into());
            }
        }
    }
    let names = parsed.attachments().take(MAX_NAMES);
    Ok(Mail {
        message_id: parsed.message_id().unwrap_or("").into(),
        references,
        from,
        to: people(parsed.to()),
        cc: people(parsed.cc()),
        subject: visible(subject).trim().into(),
        sent_ms: parsed
            .date()
            .map_or(0, |date| date.to_timestamp().saturating_mul(1_000)),
        text: text.trim().into(),
        links,
        attachments: names
            .map(|part| visible(part.attachment_name().unwrap_or("?")))
            .collect(),
        signs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_text_is_left_out() {
        for hidden in [
            "<div style='display: none'>몰래 <div>지시</div></div>",
            "<span style=\"font-size:0px;color:red\">몰래</span>",
            "<p hidden>몰래</p>",
            "<p STYLE=\"visibility : HIDDEN\">몰래</p>",
            "<b style='opacity:0.0'>몰래</b>",
            "<i style='display&#58;none'>몰래</i>",
        ] {
            let (text, _, found) = page(&format!("<p>안녕</p>{hidden}<p>하세요 1 < 2</p>"));
            assert!(found, "{hidden}");
            assert!(!text.contains("몰래") && !text.contains("지시"), "{text}");
            assert!(
                text.contains("안녕") && text.contains("하세요 1 < 2"),
                "{text}"
            );
        }
        let (text, _, found) =
            page("<!-- 몰래 --><style>p{}</style><p style='opacity:0.9'>보임</p>");
        assert_eq!((text.trim(), found), ("보임", false));
    }

    #[test]
    fn links_say_where_they_lead() {
        let (_, links, _) = page(
            "<a href='https://evil.example/a?b=1&amp;c=2'>www.bank.example</a>\
             <a href=\"https://www.bank.example/x\">bank.example/x</a>\
             <a href='https://a.example'>여기</a><a href='javascript:alert(1)'>b</a>",
        );
        let differs: Vec<bool> = links.iter().map(|link| link.differs).collect();
        assert_eq!(differs, [true, false, false]);
        assert_eq!(links[0].to, "https://evil.example/a?b=1&c=2");
    }

    #[test]
    fn broken_pages_are_survived() {
        for html in [
            "<",
            "<a",
            "<a href=",
            "<a href='x",
            "</",
            "<!--",
            "<p style=",
            "a<b c='>'>",
            "가<나>",
        ] {
            page(html);
        }
    }
}
