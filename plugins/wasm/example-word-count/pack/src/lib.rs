//! Counts words, characters and lines. The smallest useful WASM pack.

use lattice_pack_sdk::{
    export_pack, input, read_all, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct WordCount;

export_pack!(WordCount);

#[derive(Deserialize)]
struct Input {
    text: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Count {
    words: usize,
    characters: usize,
    lines: usize,
}

impl Pack for WordCount {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let text = match (input::<Input>(request)?.text, request.blob("document")) {
            (Some(text), _) => text,
            (None, Some(file)) => String::from_utf8(read_all(host, file, MAX_FILE_BYTES)?)
                .map_err(|_| PackError::invalid("the file is not UTF-8 text").at("/document"))?,
            (None, None) => {
                return Err(PackError::invalid("give a text or a file").at("/text"));
            }
        };
        Outcome::of(&count(&text))
    }
}

fn count(text: &str) -> Count {
    Count {
        words: text.split_whitespace().count(),
        characters: text.chars().filter(|c| !matches!(c, '\r' | '\n')).count(),
        lines: text.lines().count(),
    }
}

#[cfg(test)]
mod tests {
    use lattice_pack_sdk::testing::MemoryHost;
    use lattice_pack_sdk::ErrorCode;
    use serde_json::json;

    use super::*;

    #[test]
    fn counts_text_and_files_alike() -> PackResult<()> {
        let text = "안녕 세상\r\nhello  world\n";
        let expected = json!({"words": 4, "characters": 17, "lines": 2});
        let direct = MemoryHost::for_pack::<WordCount>()?;
        assert_eq!(
            direct
                .run::<WordCount>("count", json!({"text": text}))?
                .output,
            expected
        );
        let file = MemoryHost::for_pack::<WordCount>()?.file(
            "document",
            "a.txt",
            "text/plain",
            text.as_bytes(),
        );
        assert_eq!(file.run::<WordCount>("count", json!({}))?.output, expected);
        Ok(())
    }

    #[test]
    fn empty_text_counts_as_nothing() {
        assert_eq!(
            count(""),
            Count {
                words: 0,
                characters: 0,
                lines: 0
            }
        );
    }

    #[test]
    fn missing_or_unreadable_input_is_explained() -> PackResult<()> {
        let nothing = MemoryHost::for_pack::<WordCount>()?.run::<WordCount>("count", json!({}));
        assert_eq!(
            nothing.err().map(|error| error.code),
            Some(ErrorCode::InvalidInput)
        );
        let binary = MemoryHost::for_pack::<WordCount>()?
            .file("document", "a.txt", "text/plain", &[0xff, 0xfe])
            .run::<WordCount>("count", json!({}));
        assert_eq!(
            binary.err().and_then(|error| error.field).as_deref(),
            Some("/document")
        );
        Ok(())
    }
}
