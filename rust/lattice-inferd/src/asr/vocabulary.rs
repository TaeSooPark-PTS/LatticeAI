use lattice_harness_api::{HarnessError, HarnessResult};

const SPACE: &str = "\u{2581}";

/// The words behind the numbers that a recognition model answers with.
#[derive(Debug)]
pub struct Vocabulary(Vec<Box<[u8]>>);

impl Vocabulary {
    /// Reads a list of byte strings. A length under 128 takes one byte, and a longer one two.
    pub fn read(bytes: &[u8]) -> HarnessResult<Self> {
        let broken = || HarnessError::invalid("the vocabulary file is broken");
        let mut tokens = Vec::new();
        let mut rest = bytes;
        while let Some((&first, after)) = rest.split_first() {
            let mut length = usize::from(first);
            rest = after;
            if length >= 128 {
                let (&second, after) = rest.split_first().ok_or_else(broken)?;
                length = length - 128 + usize::from(second) * 128;
                rest = after;
            }
            let (token, after) = rest.split_at_checked(length).ok_or_else(broken)?;
            tokens.push(token.into());
            rest = after;
        }
        if tokens.is_empty() {
            return Err(broken());
        }
        Ok(Self(tokens))
    }

    /// Joins tokens into text. Marks such as `<s>` are left out.
    pub fn text(&self, tokens: &[usize]) -> String {
        let mut bytes = Vec::new();
        for token in tokens.iter().filter_map(|token| self.0.get(*token)) {
            let mark = token.len() > 2 && token.starts_with(b"<") && token.ends_with(b">");
            if !mark {
                bytes.extend_from_slice(token);
            }
        }
        String::from_utf8_lossy(&bytes)
            .replace(SPACE, " ")
            .trim()
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_join_into_words() {
        let mut file = vec![3];
        file.extend_from_slice(b"<s>");
        file.push(5);
        file.extend_from_slice("\u{2581}hi".as_bytes());
        file.extend_from_slice(&[1, 0xEA, 2, 0xB0, 0x80]);
        file.extend_from_slice(&[128 + 72, 1]);
        file.extend_from_slice(&[b'x'; 200]);
        let vocabulary = Vocabulary::read(&file).expect("vocabulary");
        assert_eq!(vocabulary.0.len(), 5);
        assert_eq!(vocabulary.text(&[0, 1, 2, 3, 99]), "hi가");
        assert_eq!(vocabulary.text(&[4]).len(), 200);
        assert!(Vocabulary::read(&[5, 1]).is_err());
        assert!(Vocabulary::read(&[]).is_err());
    }
}
