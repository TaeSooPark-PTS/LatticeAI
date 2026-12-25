//! Reads the plain text form of STEP files, ISO 10303-21, one record at a time.

use std::collections::HashMap;

/// Longest file that is read.
pub const MOST_TEXT: usize = 48 * 1024 * 1024;
/// How deep lists may lie within lists.
const DEEPEST: usize = 24;

/// One value of a record.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Link(u64),
    Number(f64),
    Text(String),
    Name(String),
    List(Vec<Value>),
    /// A value that says its type, as `LENGTH_MEASURE(1.0)`.
    Typed(String, Vec<Value>),
    /// Left out, `$`.
    Missing,
    /// Follows from other values, `*`.
    Derived,
}

impl Value {
    pub fn link(&self) -> Option<u64> {
        match self {
            Self::Link(id) => Some(*id),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Typed(_, values) => values.first().and_then(Self::number),
            _ => None,
        }
    }

    pub fn list(&self) -> Option<&[Value]> {
        match self {
            Self::List(values) => Some(values),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Name(name) => Some(name),
            _ => None,
        }
    }

    pub fn truth(&self) -> Option<bool> {
        match self.name()? {
            "T" => Some(true),
            "F" => Some(false),
            _ => None,
        }
    }
}

/// A record: one type with its values, or several types that describe the same thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Record(pub Vec<(String, Vec<Value>)>);

impl Record {
    pub fn part(&self, name: &str) -> Option<&[Value]> {
        let own = self.0.iter().find(|part| part.0 == name);
        own.map(|part| part.1.as_slice())
    }

    /// The type of a record that has only one.
    pub fn kind(&self) -> &str {
        match self.0.as_slice() {
            [part] => &part.0,
            _ => "",
        }
    }

    pub fn values(&self) -> &[Value] {
        self.0.first().map_or(&[], |part| part.1.as_slice())
    }
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn fail<T>(&self, what: &str) -> Result<T, String> {
        let line = self.text[..self.at.min(self.text.len())]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        Err(format!("{what} in line {}", line + 1))
    }

    fn skip(&mut self) {
        loop {
            while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
                self.at += 1;
            }
            if !self.text[self.at.min(self.text.len())..].starts_with(b"/*") {
                return;
            }
            let rest = &self.text[self.at..];
            let end = rest.windows(2).position(|pair| pair == b"*/");
            self.at += end.map_or(rest.len(), |end| end + 2);
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn take(&mut self, wanted: u8) -> bool {
        self.skip();
        let taken = self.peek() == Some(wanted);
        self.at += usize::from(taken);
        taken
    }

    fn expect(&mut self, wanted: u8) -> Result<(), String> {
        if self.take(wanted) {
            return Ok(());
        }
        self.fail(&format!("“{}” is missing", char::from(wanted)))
    }

    fn word(&mut self) -> String {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.text[start..self.at]).to_ascii_uppercase()
    }

    /// Passes a text without reading it.
    fn pass_text(&mut self) -> Result<&[u8], String> {
        self.at += 1;
        let start = self.at;
        loop {
            match self.peek() {
                None => return self.fail("a text has no end"),
                Some(b'\'') if self.text.get(self.at + 1) == Some(&b'\'') => self.at += 2,
                Some(b'\'') => {
                    self.at += 1;
                    return Ok(&self.text[start..self.at - 1]);
                }
                Some(_) => self.at += 1,
            }
        }
    }

    fn id(&mut self) -> Result<u64, String> {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        let digits = String::from_utf8_lossy(&self.text[start..self.at]);
        digits
            .parse()
            .or_else(|_| self.fail("a record has a wrong number"))
    }

    fn values(&mut self, depth: usize) -> Result<Vec<Value>, String> {
        if depth > DEEPEST {
            return self.fail("lists lie too deep in each other");
        }
        self.expect(b'(')?;
        let mut values = Vec::new();
        if self.take(b')') {
            return Ok(values);
        }
        loop {
            values.push(self.value(depth)?);
            if self.take(b')') {
                return Ok(values);
            }
            self.expect(b',')?;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        self.skip();
        match self.peek() {
            Some(b'#') => {
                self.at += 1;
                self.id().map(Value::Link)
            }
            Some(b'$') => {
                self.at += 1;
                Ok(Value::Missing)
            }
            Some(b'*') => {
                self.at += 1;
                Ok(Value::Derived)
            }
            Some(b'\'') => Ok(Value::Text(decode(self.pass_text()?))),
            Some(b'"') => {
                self.at += 1;
                let word = self.word();
                self.expect(b'"')?;
                Ok(Value::Text(word))
            }
            Some(b'.') => {
                self.at += 1;
                let word = self.word();
                self.expect(b'.')?;
                Ok(Value::Name(word))
            }
            Some(b'(') => self.values(depth + 1).map(Value::List),
            Some(byte) if byte.is_ascii_digit() || byte == b'-' || byte == b'+' => {
                let start = self.at;
                while self.peek().is_some_and(|byte| {
                    byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b'e' | b'E')
                }) {
                    self.at += 1;
                }
                let digits = String::from_utf8_lossy(&self.text[start..self.at]).into_owned();
                match digits.parse::<f64>() {
                    Ok(number) if number.is_finite() => Ok(Value::Number(number)),
                    _ => self.fail("a number is wrong"),
                }
            }
            Some(byte) if byte.is_ascii_alphabetic() => {
                let word = self.word();
                Ok(Value::Typed(word, self.values(depth + 1)?))
            }
            _ => self.fail("a value is missing"),
        }
    }

    fn part(&mut self) -> Result<(String, Vec<Value>), String> {
        self.skip();
        let name = self.word();
        if name.is_empty() {
            return self.fail("a record has no type");
        }
        Ok((name, self.values(0)?))
    }

    /// Goes to the `;` that ends a record.
    fn pass(&mut self) -> Result<(), String> {
        loop {
            self.skip();
            match self.peek() {
                None => return self.fail("a record has no end"),
                Some(b'\'') => {
                    self.pass_text()?;
                }
                Some(b';') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(_) => self.at += 1,
            }
        }
    }
}

/// A file whose records are looked up by their numbers.
pub struct File<'a> {
    text: &'a [u8],
    places: HashMap<u64, usize>,
    /// Numbers of the records in the order of the file.
    pub order: Vec<u64>,
    /// Names of the schemas that the file follows.
    pub schemas: Vec<String>,
}

impl<'a> File<'a> {
    pub fn open(text: &'a [u8]) -> Result<Self, String> {
        if text.len() > MOST_TEXT {
            return Err(format!("the file is larger than {} MiB", MOST_TEXT >> 20));
        }
        let mut reader = Reader { text, at: 0 };
        if text.starts_with(&[0xef, 0xbb, 0xbf]) {
            reader.at = 3;
        }
        reader.skip();
        if reader.word() != "ISO-10303-21" {
            return Err("this is not a STEP file".to_owned());
        }
        reader.expect(b';')?;
        let mut file = Self {
            text,
            places: HashMap::new(),
            order: Vec::new(),
            schemas: Vec::new(),
        };
        let mut data = false;
        loop {
            reader.skip();
            if reader.take(b'#') {
                let id = reader.id()?;
                reader.expect(b'=')?;
                if file.places.insert(id, reader.at).is_some() {
                    return reader.fail(&format!("record #{id} exists twice"));
                }
                file.order.push(id);
                reader.pass()?;
                continue;
            }
            let start = reader.at;
            match reader.word().as_str() {
                "HEADER" | "ENDSEC" => reader.pass()?,
                "DATA" => {
                    data = true;
                    reader.pass()?;
                }
                "FILE_SCHEMA" => {
                    reader.at = start;
                    let (_, values) = reader.part()?;
                    let names = values.first().and_then(Value::list).unwrap_or_default();
                    file.schemas = names
                        .iter()
                        .filter_map(|name| Some(name.text()?.to_owned()))
                        .collect();
                    reader.pass()?;
                }
                "END-ISO-10303-21" if data => return Ok(file),
                "" => return reader.fail("the file breaks off or holds something unknown"),
                _ => reader.pass()?,
            }
        }
    }

    pub fn record(&self, id: u64) -> Result<Record, String> {
        let at = self.places.get(&id);
        let at = *at.ok_or_else(|| format!("record #{id} is missing"))?;
        let mut reader = Reader {
            text: self.text,
            at,
        };
        let mut parts = Vec::new();
        if reader.take(b'(') {
            while !reader.take(b')') {
                parts.push(reader.part()?);
            }
        } else {
            parts.push(reader.part()?);
        }
        Ok(Record(parts))
    }

    /// The type of a record without reading its values. Empty when it has several.
    pub fn kind(&self, id: u64) -> String {
        let at = self.places.get(&id).copied().unwrap_or(self.text.len());
        let mut reader = Reader {
            text: self.text,
            at,
        };
        reader.skip();
        reader.word()
    }
}

fn decode(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes).replace("''", "'");
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw.as_str();
    while let Some(at) = rest.find('\\') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        let wide = |mark: &str| {
            let inner = rest.strip_prefix(mark)?;
            let end = inner.find("\\X0\\")?;
            Some((&inner[..end], &inner[end + 4..]))
        };
        if let Some((digits, after)) = wide("\\X2\\") {
            let units: Vec<u16> = codes(digits, 4).map(|code| code as u16).collect();
            text.push_str(&String::from_utf16_lossy(&units));
            rest = after;
        } else if let Some((digits, after)) = wide("\\X4\\") {
            text.extend(codes(digits, 8).filter_map(char::from_u32));
            rest = after;
        } else if let (true, Some(digits)) = (rest.starts_with("\\X\\"), rest.get(3..5)) {
            text.extend(codes(digits, 2).filter_map(char::from_u32));
            rest = &rest[5..];
        } else if let Some(letter) = rest
            .strip_prefix("\\S\\")
            .and_then(|own| own.chars().next())
        {
            text.extend(char::from_u32(u32::from(letter) + 128));
            rest = &rest[3 + letter.len_utf8()..];
        } else {
            text.push('\\');
            rest = rest.strip_prefix("\\\\").unwrap_or(&rest[1..]);
        }
    }
    text.push_str(rest);
    text
}

fn codes(digits: &str, size: usize) -> impl Iterator<Item = u32> + '_ {
    (0..digits.len() / size)
        .filter_map(move |index| digits.get(index * size..(index + 1) * size))
        .filter_map(|code| u32::from_str_radix(code, 16).ok())
}

/// Writes a text so that every reader gets the same characters back.
pub fn text(value: &str) -> String {
    let mut out = String::from("'");
    let mut wide = false;
    for letter in value.chars() {
        let plain = (' '..='~').contains(&letter);
        if plain == wide {
            out.push_str(if wide { "\\X0\\" } else { "\\X2\\" });
            wide = !wide;
        }
        match letter {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            _ if plain => out.push(letter),
            _ => {
                for unit in letter.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("{unit:04X}"));
                }
            }
        }
    }
    out.push_str(if wide { "\\X0\\'" } else { "'" });
    out
}

/// Writes a number so that reading it gives exactly the same number.
pub fn number(value: f64) -> String {
    let size = value.abs();
    if size == 0.0 || (1e-5..1e15).contains(&size) {
        let digits = format!("{value}");
        return if digits.contains('.') {
            digits
        } else {
            digits + "."
        };
    }
    let digits = format!("{value:e}");
    let (front, power) = digits.split_once('e').unwrap_or((&digits, "0"));
    let point = if front.contains('.') { "" } else { "." };
    format!("{front}{point}E{power}")
}
