//! Splits Korean words into the parts that a search index can match.
//!
//! A Korean word carries its particle or verb ending with it, and compound nouns are written
//! with or without spaces, so the same term appears in many written forms. [`analyze`] removes
//! the tail by rule and splits compounds with a small embedded noun list. No external
//! dictionary is loaded.

mod compound;
pub mod forms;
mod syllable;
mod tail;

pub use compound::is_noun;
pub use syllable::is_hangul;
pub use tail::is_attached_particle;

/// Identifies the rules and the noun list, so that stored index rows can name what built them.
pub const ANALYZER_VERSION: u32 = 3;

/// One written word, reduced to what it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// The word without its particle or ending. Equal to the input when nothing was removed.
    pub stem: String,
    /// The nouns inside a compound stem, in order. Empty when the stem is not a compound.
    pub parts: Vec<String>,
}

/// Analyzes one run of Hangul syllables, such as `보안정책에서는`.
///
/// Text with any other character in it is returned as it is.
pub fn analyze(run: &str) -> Word {
    if run.is_empty() || !run.chars().all(is_hangul) {
        return Word {
            stem: run.to_string(),
            parts: Vec::new(),
        };
    }
    let stem = tail::stem(run);
    if stem == run && !compound::ends_in_noun(run) {
        if let Some(root) = tail::verb_root(run) {
            return Word {
                stem: root,
                parts: Vec::new(),
            };
        }
    }
    Word {
        parts: compound::parts(stem),
        stem: stem.to_string(),
    }
}

/// Words that ask or connect instead of naming something, compared after [`analyze`].
const FILLERS: &str = "가장 것 것들 경우 관련 관한 그것 그때 그런 그럼 그리고 그러나 그래서 그러면 \
    누가 누구 누구였 누구인 다른 다시 대한 대해 대해서 따라 따라서 때문 또는 많이 모두 모든 무슨 무엇 \
    무엇무엇 뭐가 뭐였 뭔가 뭔지 방금 보여주 보여줘 비해 알고 알려 알려주 알려줄 알려줘 알아봐 어느 \
    어디 어디서 어떠 어떤 어떻게 언제 언제까지 언제부터 얼마 얼마나 없는 없이 에서 여기 우리 위한 위해 \
    위해서 이것 이런 이번 있나 있는 있어 있었 있으 저것 저는 제가 정리해줘 정말 좀 주세요 지금 찾아 \
    찾아줘 통한 통해 통해서 하는 하면 했던 해줘 해주세요";

/// Reports whether a word only carries the question, such as `알려줘` or `무엇`.
pub fn is_filler(word: &str) -> bool {
    FILLERS.split_whitespace().any(|filler| filler == word)
}

#[cfg(test)]
mod tests;
