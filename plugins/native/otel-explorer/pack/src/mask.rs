//! Takes secrets out of everything that was read, before anything else sees it.
//!
//! Three things give a secret away: its own form, such as `ghp_…`, the name before it, such as
//! `password=`, and being a long run of characters without a pattern.

use std::borrow::Cow;
use std::collections::BTreeMap;

use lattice_pack_sdk::{PackError, PackResult};
use regex::{Captures, Regex, RegexSet};
use serde::Serialize;

use crate::model::{Any, Attributes, Data, Item, Origin, Point, Scope};
use crate::name::is_secret;

/// How a kind of secret looks. When the pattern has a group, only the group is hidden.
const FORMS: [(&str, &str); 27] = [
    (
        "private_key",
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    ),
    (
        "jwt",
        r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]*)*",
    ),
    ("aws_key", r"\b(?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16}\b"),
    (
        "github_token",
        r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})",
    ),
    (
        "gitlab_token",
        r"\bgl(?:pat|ptt|dt|rt|cbt)-[A-Za-z0-9_-]{20,}",
    ),
    ("slack_token", r"\bx(?:ox[abeoprs]|app)-[A-Za-z0-9-]{10,}"),
    (
        "webhook",
        r"\bhooks\.slack\.com/(?:services|workflows)/([A-Za-z0-9/_-]{12,})",
    ),
    (
        "webhook",
        r"\bdiscord(?:app)?\.com/api/webhooks/([0-9]+/[A-Za-z0-9_-]{12,})",
    ),
    (
        "stripe_key",
        r"\b(?:[rs]k_(?:live|test)|whsec)_[A-Za-z0-9]{16,}",
    ),
    ("api_key", r"\bsk-[A-Za-z0-9_-]{16,}"),
    ("google_key", r"\bAIza[A-Za-z0-9_-]{30,}"),
    ("google_key", r"\bya29\.[A-Za-z0-9_-]{20,}"),
    ("npm_token", r"\bnpm_[A-Za-z0-9]{30,}"),
    ("pypi_token", r"\bpypi-[A-Za-z0-9_-]{30,}"),
    ("huggingface_token", r"\bhf_[A-Za-z0-9]{30,}"),
    (
        "sendgrid_key",
        r"\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}",
    ),
    ("telegram_token", r"\b[0-9]{8,10}:[A-Za-z0-9_-]{35}\b"),
    (
        "api_key",
        r"\b(?:dop_v1_[a-f0-9]{64}|dapi[a-f0-9]{32}|shp(?:at|ss|ca)_[a-fA-F0-9]{32}|AGE-SECRET-KEY-1[0-9A-Z]{50,}|lin_api_[A-Za-z0-9]{30,}|ntn_[A-Za-z0-9]{30,})",
    ),
    (
        "bearer_token",
        r#"(?i)\bbearer(?:\s+|%20|\+)([A-Za-z0-9._~+/=-]{8,})"#,
    ),
    (
        "password",
        r#"(?i)\bbasic\s+([A-Za-z0-9+/]{8,}={1,2}|[A-Za-z0-9+/]{24,})"#,
    ),
    (
        "url_password",
        r#"(?i)\b[a-z][a-z0-9+.-]{1,30}://[^\s/:@"'<>]*:([^\s/@"'<>]+)@"#,
    ),
    (
        "signature",
        r#"(?i)[?&;](?:sig|signature|x-amz-signature|x-amz-credential|x-amz-security-token|x-goog-signature|key|code|state|auth)=([^&\s"'<>#;]{6,})"#,
    ),
    (
        "password",
        r#"(?i)(?:^|\s)--?(?:password|passwd|pass|token|secret|api-?key|auth-?token|access-?token)\s+["']?([^\s"']{3,})"#,
    ),
    (
        "personal_number",
        r"\b[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])-[1-8][0-9]{6}\b",
    ),
    ("card_number", CARD),
    ("named", NAMED),
    ("random", RUN),
];

const CARD: &str = r"\b(?:4[0-9]{3}|5[1-5][0-9]{2}|2[2-7][0-9]{2}|6(?:011|5[0-9]{2})|9[0-9]{3})([ -]?)[0-9]{4}[ -]?[0-9]{4}[ -]?[0-9]{4}\b|\b3[47][0-9]{2}[ -]?[0-9]{6}[ -]?[0-9]{5}\b";

/// A name that may be secret, up to what stands under it.
const NAMED: &str = r#"(?i)([a-z0-9_.\-]*(?:passw|passphrase|passcode|pwd|secret|credential|key|token|authorization|cookie|csrf|xsrf|jwt|otp|session|connection.?string|recovery.?code|verification.?code|비밀번호|암호|토큰|비밀키|인증번호)[a-z0-9_.\-]*)\\*["']?\]?\s{0,3}(?:=>|:=|[:=])[ \t]{0,3}"#;

/// A long run of letters and digits.
const RUN: &str = r"[A-Za-z0-9+/_=-]{24,}";

/// How often each kind of secret was hidden.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Masked {
    pub kind: &'static str,
    pub count: u64,
}

pub struct Mask {
    any: RegexSet,
    forms: Vec<(&'static str, Regex)>,
    line_end: Regex,
    found: BTreeMap<&'static str, u64>,
}

impl Mask {
    pub fn new() -> PackResult<Self> {
        let broken = |error: regex::Error| PackError::internal(error.to_string());
        let forms = FORMS
            .iter()
            .map(|(kind, form)| Ok((*kind, Regex::new(form).map_err(broken)?)))
            .collect::<PackResult<_>>()?;
        Ok(Self {
            any: RegexSet::new(FORMS.iter().map(|(_, form)| form)).map_err(broken)?,
            forms,
            line_end: Regex::new(r#"^[^\r\n"']*"#).map_err(broken)?,
            found: BTreeMap::new(),
        })
    }

    /// Starts to count anew.
    pub fn forget(&mut self) {
        self.found.clear();
    }

    /// What was hidden so far.
    pub fn found(&self) -> Vec<Masked> {
        self.found
            .iter()
            .map(|(kind, count)| Masked {
                kind,
                count: *count,
            })
            .collect()
    }

    /// Hides the secrets in a text.
    pub fn text(&mut self, text: &mut String) {
        if let Cow::Owned(hidden) = self.hide(text) {
            *text = hidden;
        }
    }

    fn hide<'t>(&mut self, text: &'t str) -> Cow<'t, str> {
        if text.len() < 6 {
            return Cow::Borrowed(text);
        }
        let mut text = Cow::Borrowed(text);
        for index in self.any.matches(&text) {
            let (kind, form) = &self.forms[index];
            let hidden = match *kind {
                "named" => named(form, &self.line_end, &text, &mut self.found),
                "random" => each(form, &text, kind, &mut self.found, &|whole| {
                    random_parts(whole.get(0).map_or("", |all| all.as_str()))
                }),
                "card_number" => each(form, &text, kind, &mut self.found, &|whole| {
                    let digits = whole.get(0).map_or("", |all| all.as_str());
                    if is_card(digits) {
                        vec![(0, digits.len())]
                    } else {
                        Vec::new()
                    }
                }),
                kind => each(form, &text, kind, &mut self.found, &|whole| {
                    let start = whole.get(0).map_or(0, |all| all.start());
                    whole
                        .get(1)
                        .or_else(|| whole.get(0))
                        .filter(|part| !part.as_str().starts_with("[masked:"))
                        .map(|part| vec![(part.start() - start, part.end() - start)])
                        .unwrap_or_default()
                }),
            };
            if let Some(hidden) = hidden {
                text = Cow::Owned(hidden);
            }
        }
        text
    }

    fn whole(&mut self, value: &mut Any) {
        match value {
            Any::Empty | Any::Flag(_) => {}
            Any::List(items) => items.iter_mut().for_each(|item| self.whole(item)),
            Any::Map(fields) => fields.iter_mut().for_each(|(_, value)| self.whole(value)),
            Any::Text(text) if is_harmless(text) || text.starts_with("[masked:") => {}
            Any::Text(_) | Any::Whole(_) | Any::Real(_) => {
                *value = Any::Text("[masked:named]".to_string());
                *self.found.entry("named").or_default() += 1;
            }
        }
    }

    pub fn any(&mut self, value: &mut Any) {
        match value {
            Any::Text(text) => self.text(text),
            Any::List(items) => self.list(items),
            Any::Map(fields) => self.attributes(fields),
            Any::Whole(number) if is_card_number(*number) => {
                *value = Any::Text("[masked:card_number]".to_string());
                *self.found.entry("card_number").or_default() += 1;
            }
            _ => {}
        }
    }

    /// The word after `--password` in the arguments of a program is a secret too.
    fn list(&mut self, items: &mut [Any]) {
        let mut secret = false;
        for item in items {
            let follows = std::mem::take(&mut secret);
            match item {
                Any::Text(text) if text.starts_with('-') && !text.contains('=') => {
                    secret = is_secret(text);
                    self.text(text);
                }
                _ if follows => self.whole(item),
                _ => self.any(item),
            }
        }
    }

    pub fn attributes(&mut self, attributes: &mut Attributes) {
        // WHY: headers are often written as pairs such as `{"name": "Cookie", "value": "…"}`.
        let names_secret = attributes.iter().any(|(name, value)| {
            matches!(name.as_str(), "name" | "key" | "Name" | "Key")
                && matches!(value, Any::Text(text) if is_secret(text))
        });
        for (name, value) in attributes {
            if is_secret(name) || (names_secret && name.eq_ignore_ascii_case("value")) {
                self.whole(value);
            } else {
                self.any(value);
            }
            self.text(name);
        }
    }

    pub fn origin(&mut self, origin: &mut Origin) {
        let mut resource = Attributes::clone(&origin.resource);
        self.attributes(&mut resource);
        let mut scope = Scope::clone(&origin.scope);
        self.text(&mut scope.name);
        self.text(&mut scope.version);
        self.attributes(&mut scope.attributes);
        origin.resource = resource.into();
        origin.scope = scope.into();
    }

    pub fn item(&mut self, item: &mut Item) {
        match item {
            Item::Span(span) => {
                self.text(&mut span.name);
                self.text(&mut span.status_message);
                self.text(&mut span.state);
                self.attributes(&mut span.attributes);
                for event in &mut span.events {
                    self.text(&mut event.name);
                    self.attributes(&mut event.attributes);
                }
                for link in &mut span.links {
                    self.attributes(&mut link.attributes);
                }
            }
            Item::Log(log) => {
                self.any(&mut log.body);
                self.text(&mut log.severity_text);
                self.text(&mut log.event);
                self.attributes(&mut log.attributes);
            }
            Item::Metric(metric) => {
                self.text(&mut metric.name);
                self.text(&mut metric.description);
                self.text(&mut metric.unit);
                match &mut metric.data {
                    Data::Gauge(points) | Data::Sum { points, .. } => self.points(points),
                    Data::Histogram(points, _) => self.points(points),
                    Data::Exponential(points, _) => self.points(points),
                    Data::Summary(points) => self.points(points),
                }
            }
        }
    }

    fn points<T>(&mut self, points: &mut [Point<T>]) {
        for point in points {
            self.attributes(&mut point.attributes);
        }
    }
}

/// Values that no secret has.
fn is_harmless(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "" | "true" | "false" | "null" | "none" | "nil" | "undefined" | "missing" | "empty" | "-"
    ) || value
        .bytes()
        .all(|byte| matches!(byte, b'*' | b'x' | b'X' | b'.'))
}

/// Replaces parts of every match. `parts` says which, counted from the start of the match.
fn each(
    form: &Regex,
    text: &str,
    kind: &'static str,
    found: &mut BTreeMap<&'static str, u64>,
    parts: &dyn Fn(&Captures<'_>) -> Vec<(usize, usize)>,
) -> Option<String> {
    let mut hidden = String::new();
    let mut done = 0;
    for captures in form.captures_iter(text) {
        let start = captures.get(0).map_or(0, |whole| whole.start());
        for (from, to) in parts(&captures) {
            hidden.push_str(&text[done..start + from]);
            hidden.push_str("[masked:");
            hidden.push_str(kind);
            hidden.push(']');
            done = start + to;
            *found.entry(kind).or_default() += 1;
        }
    }
    (done > 0).then(|| hidden + &text[done..])
}

/// What stands between the brackets that a value starts with, on the same line.
fn inside(text: &str) -> Option<(usize, usize)> {
    let open = text
        .chars()
        .next()
        .filter(|c| matches!(c, '{' | '[' | '(' | '<'))?;
    if text.starts_with("[masked:") {
        return Some((0, 0));
    }
    let close = match open {
        '{' => '}',
        '[' => ']',
        '(' => ')',
        _ => '>',
    };
    let mut depth = 0;
    for (at, letter) in text.char_indices() {
        match letter {
            letter if letter == open => depth += 1,
            letter if letter == close => {
                depth -= 1;
                if depth == 0 {
                    return Some((1, at));
                }
            }
            '\n' | '\r' => return Some((1, at)),
            _ => {}
        }
    }
    Some((1, text.len()))
}

/// Where a value starts and ends, without its quotes.
fn value(text: &str) -> (usize, usize) {
    let slashes = text.len() - text.trim_start_matches('\\').len();
    let Some(quote) = text[slashes..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))
    else {
        if let Some(inside) = inside(text) {
            return inside;
        }
        let ends = |letter: char| {
            letter.is_whitespace()
                || matches!(
                    letter,
                    ',' | ';' | '&' | '"' | '\'' | ')' | ']' | '}' | '<' | '>'
                )
        };
        let end = text.find(ends).unwrap_or(text.len());
        return (0, end);
    };
    let start = slashes + 1;
    // WHY: a quote inside of a text that was escaped n times has more slashes than the one that ends it.
    let mut run = 0;
    for (at, letter) in text[start..].char_indices() {
        if letter == quote && run % (2 * (slashes + 1)) == slashes {
            return (start, start + at - slashes);
        }
        if letter == '\n' {
            return (start, start + at);
        }
        run = if letter == '\\' { run + 1 } else { 0 };
    }
    (start, text.len())
}

/// Hides what stands under a secret name. A cookie and a header go on to the end of the line.
fn named(
    form: &Regex,
    line_end: &Regex,
    text: &str,
    found: &mut BTreeMap<&'static str, u64>,
) -> Option<String> {
    let mut hidden = String::new();
    let mut done = 0;
    let mut at = 0;
    while let Some(captures) = form.captures_at(text, at) {
        let (Some(whole), Some(name)) = (captures.get(0), captures.get(1)) else {
            break;
        };
        // WHY: the value can itself be a name with a secret, as in `key: password=…`.
        at = whole.end();
        if !is_secret(name.as_str()) {
            continue;
        }
        let (from, to) = value(&text[at..]);
        let (start, mut end) = (at + from, at + to);
        let bare = &text[start..end];
        if is_harmless(bare) || bare.starts_with("[masked:") {
            continue;
        }
        let long = name.as_str().to_ascii_lowercase();
        if long.ends_with("cookie") || long.ends_with("authorization") {
            end = end.max(start + line_end.find(&text[start..]).map_or(0, |rest| rest.end()));
        }
        hidden.push_str(&text[done..start]);
        hidden.push_str("[masked:named]");
        done = end;
        at = end;
        *found.entry("named").or_default() += 1;
    }
    (done > 0).then(|| hidden + &text[done..])
}

/// The check digit that every card number has.
fn is_card(text: &str) -> bool {
    let digits: Vec<u32> = text
        .chars()
        .filter_map(|letter| letter.to_digit(10))
        .collect();
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(place, digit)| match (place % 2, digit * 2) {
            (0, _) => *digit,
            (_, double) if double > 9 => double - 9,
            (_, double) => double,
        })
        .sum();
    sum.is_multiple_of(10) && digits.iter().any(|digit| *digit != digits[0])
}

fn is_card_number(number: i64) -> bool {
    static CARD_ONLY: std::sync::OnceLock<Option<Regex>> = std::sync::OnceLock::new();
    if !(300_000_000_000_000..=9_999_999_999_999_999).contains(&number) {
        return false;
    }
    let digits = number.to_string();
    CARD_ONLY
        .get_or_init(|| Regex::new(CARD).ok())
        .as_ref()
        .is_some_and(|form| form.is_match(&digits))
        && is_card(&digits)
}

/// The parts of a long run that look as if drawn by chance.
fn random_parts(run: &str) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let ends = run
        .match_indices(['/', '-', '_'])
        .map(|(at, _)| at)
        .chain([run.len()]);
    let mut pieces = Vec::new();
    for end in ends {
        pieces.push((start, end));
        start = end + 1;
    }
    if is_random(run) && pieces.iter().filter(|(a, b)| b - a >= 3).count() * 14 <= run.len() {
        return vec![(0, run.len())];
    }
    for (from, to) in pieces {
        if to - from >= 24 && is_random(&run[from..to]) {
            parts.push((from, to));
        }
    }
    parts
}

fn class(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => 0,
        b'A'..=b'Z' => 1,
        b'a'..=b'z' => 2,
        _ => 3,
    }
}

/// Words keep to one kind of letter for a while. What is drawn by chance jumps all the time.
fn is_random(run: &str) -> bool {
    let bytes = run.as_bytes();
    let has = |wanted: u8| bytes.iter().filter(|byte| class(**byte) == wanted).count();
    if has(0) < 2 || has(1) < 3 || has(2) < 3 {
        return false;
    }
    let jumps = bytes
        .windows(2)
        .filter(|pair| class(pair[0]) != class(pair[1]))
        .count();
    let mut counts = [0_u32; 128];
    for byte in bytes {
        counts[usize::from(byte & 0x7F)] += 1;
    }
    let length = bytes.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let share = f64::from(*count) / length;
            -share * share.log2()
        })
        .sum();
    jumps as f64 >= 0.36 * (length - 1.0) && entropy >= 3.6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hide(text: &str) -> (String, Vec<Masked>) {
        let mut mask = Mask::new().unwrap_or_else(|error| panic!("{error}"));
        let mut text = text.to_string();
        mask.text(&mut text);
        (text, mask.found())
    }

    #[test]
    fn only_the_secret_goes() {
        for (text, hidden) in [
            (
                "password=hunter2 user=kim",
                "password=[masked:named] user=kim",
            ),
            (
                "{\"password\": \"a \\\"b\\\" c\", \"n\": 1}",
                "{\"password\": \"[masked:named]\", \"n\": 1}",
            ),
            (
                "{\\\"token\\\":\\\"abc123\\\",\\\"n\\\":1}",
                "{\\\"token\\\":\\\"[masked:named]\\\",\\\"n\\\":1}",
            ),
            (
                "postgres://app:s3cr3t@db/x",
                "postgres://app:[masked:url_password]@db/x",
            ),
            ("Cookie: a=1; sid=2\nnext", "Cookie: [masked:named]\nnext"),
            (
                "run --password hunter2 -v",
                "run --password [masked:password] -v",
            ),
            (
                "Authorization: Bearer abcdefgh12345",
                "Authorization: [masked:named]",
            ),
            ("비밀번호: 가나다라 틀림", "비밀번호: [masked:named] 틀림"),
            (
                "card 4111 1111 1111 1111 ok",
                "card [masked:card_number] ok",
            ),
            (
                r#"{\"m\":\"{\\\"token\\\":\\\"a\\\\\\\"b\\\",\\\"n\\\":1}\"}"#,
                r#"{\"m\":\"{\\\"token\\\":\\\"[masked:named]\\\",\\\"n\\\":1}\"}"#,
            ),
            (
                "password='a \\\\' user=kim",
                "password='[masked:named]' user=kim",
            ),
            ("password=p(a{s[s, next", "password=[masked:named], next"),
            (
                "password: [\"a1\", \"b2\"] n=1",
                "password: [[masked:named]] n=1",
            ),
            (
                "secret={\"v\": {\"x\": 1}} password={}",
                "secret={[masked:named]} password={}",
            ),
            ("password=(abc", "password=([masked:named]"),
            ("key: password=x1y2z3", "key: password=[masked:named]"),
        ] {
            assert_eq!(hide(text).0, hidden);
        }
    }

    #[test]
    fn secrets_go_out_of_every_shape() {
        let text = |text: &str| Any::Text(text.to_string());
        let mut all: Attributes = vec![
            (
                "args".into(),
                Any::List(vec![text("--password"), text("hunter2"), text("-v")]),
            ),
            (
                "header".into(),
                Any::Map(vec![
                    ("name".into(), text("X-Api-Key")),
                    ("value".into(), text("hunter2")),
                ]),
            ),
            ("paid.with".into(), Any::Whole(4_111_111_111_111_111)),
            ("order".into(), Any::Whole(4_111_111_111_111_112)),
            (
                "api_key".into(),
                Any::List(vec![text("hunter2"), Any::Whole(17)]),
            ),
        ];
        let mut mask = Mask::new().unwrap_or_else(|error| panic!("{error}"));
        mask.attributes(&mut all);
        let shown = format!("{all:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("17"),
            "{shown}"
        );
        assert!(!shown.contains("4111111111111111"), "{shown}");
        assert!(
            shown.contains("-v") && shown.contains("4111111111111112"),
            "{shown}"
        );
    }

    #[test]
    fn hiding_twice_changes_nothing() {
        for text in [
            "password=hunter2",
            "Authorization: Bearer abcdefgh12345",
            "https://u:p4ss@h/?sig=abcdefgh",
            "secret={\"v\": 1} password: [\"a\"]",
        ] {
            let once = hide(text).0;
            assert_eq!(hide(&once), (once.clone(), Vec::new()));
        }
    }
}
