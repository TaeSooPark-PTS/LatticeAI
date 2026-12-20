use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerFeatures {
    options: BTreeSet<String>,
    deprecated: BTreeSet<String>,
    signatures: BTreeMap<String, String>,
    descriptions: BTreeMap<String, String>,
}

fn leading_flag(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let dashes = bytes
        .iter()
        .take(2)
        .take_while(|byte| **byte == b'-')
        .count();
    if dashes == 0 || !bytes.get(dashes).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }
    let tail = bytes[dashes..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'-')
        .count();
    Some(dashes + tail)
}

fn flags_of(line: &str) -> (Vec<String>, &str) {
    let mut flags = Vec::new();
    let mut rest = line;
    while let Some(end) = leading_flag(rest) {
        flags.push(rest[..end].to_string());
        rest = &rest[end..];
        match rest.strip_prefix(',') {
            Some(after) => rest = after.trim_start(),
            None => break,
        }
    }
    (flags, rest)
}

impl ServerFeatures {
    pub fn from_help(text: &str) -> Self {
        let mut features = Self::default();
        let mut pending: Option<(Vec<String>, String)> = None;
        for line in text.lines() {
            if line.starts_with(char::is_whitespace) {
                if let Some((_, description)) = pending.as_mut() {
                    description.push(' ');
                    description.push_str(line.trim());
                }
                continue;
            }
            if let Some(entry) = pending.take() {
                features.record(entry);
            }
            let (flags, rest) = flags_of(line);
            if !flags.is_empty() {
                pending = Some((flags, rest.trim().to_string()));
            }
        }
        if let Some(entry) = pending.take() {
            features.record(entry);
        }
        features
    }

    fn record(&mut self, (flags, description): (Vec<String>, String)) {
        if description.contains("argument has been removed") {
            return;
        }
        let deprecated = description.contains("[DEPRECATED");
        let signature = description
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        for flag in flags {
            if deprecated {
                self.deprecated.insert(flag.clone());
            }
            self.signatures.insert(flag.clone(), signature.clone());
            self.descriptions.insert(flag.clone(), description.clone());
            self.options.insert(flag);
        }
    }

    pub fn from_options<I, S>(options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            deprecated: BTreeSet::new(),
            signatures: BTreeMap::new(),
            descriptions: BTreeMap::new(),
        }
    }

    pub fn with_description(mut self, flag: &str, description: &str) -> Self {
        if self.supports(flag) {
            self.descriptions
                .entry(flag.to_string())
                .and_modify(|text| {
                    text.push(' ');
                    text.push_str(description);
                })
                .or_insert_with(|| description.to_string());
        }
        self
    }

    pub fn mentions(&self, token: &str) -> bool {
        !token.is_empty()
            && self.descriptions.values().any(|text| {
                text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                    .any(|word| word == token)
            })
    }

    pub fn supports(&self, flag: &str) -> bool {
        self.options.contains(flag)
    }

    pub fn signature(&self, flag: &str) -> Option<&str> {
        self.signatures.get(flag).map(String::as_str)
    }

    pub fn deprecated(&self, flag: &str) -> bool {
        self.deprecated.contains(flag)
    }

    pub fn preferred<'a>(&self, aliases: &[&'a str]) -> Option<&'a str> {
        aliases
            .iter()
            .copied()
            .find(|flag| self.supports(flag) && !self.deprecated(flag))
            .or_else(|| aliases.iter().copied().find(|flag| self.supports(flag)))
    }

    pub fn len(&self) -> usize {
        self.options.len()
    }

    pub fn is_empty(&self) -> bool {
        self.options.is_empty()
    }

    pub fn options(&self) -> impl Iterator<Item = &str> {
        self.options.iter().map(String::as_str)
    }
}
