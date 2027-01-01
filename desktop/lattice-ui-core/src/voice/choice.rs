//! Which of the installed speech models take part, and what they read aloud.

use serde_json::Value;

/// Told to the host instead of a model when none is installed: it then goes by loudness.
const LOUDNESS: &str = "level";
const MOST_CHARS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub activity: String,
    pub recognizer: String,
    pub synthesizer: Option<String>,
    /// Whether a model tells speech from noise. Loudness alone may not open the microphone.
    pub tells_speech: bool,
}

impl Choice {
    /// Chooses from the answer of `/api/speech/models`. Without a recognizer there is no choice.
    pub fn of(answer: &Value, language: &str) -> Option<Self> {
        if answer["available"] != true {
            return None;
        }
        let installed = || {
            let models = answer["models"].as_array().into_iter().flatten();
            models.filter(|model| model["installed"] == true)
        };
        let speaks = |model: &&Value| {
            let languages = model["languages"].as_array().into_iter().flatten();
            languages.into_iter().any(|known| known == language)
        };
        let kind = |kind: &'static str| installed().filter(move |model| model["kind"] == kind);
        let name = |model: &Value| model["name"].as_str().map(ToOwned::to_owned);
        let recognizer = kind("recognition")
            .filter(speaks)
            .max_by_key(|model| model["bytes"].as_u64())
            .and_then(name)?;
        let activity = kind("voice_activity").find_map(name);
        Some(Self {
            tells_speech: activity.is_some(),
            activity: activity.unwrap_or_else(|| LOUDNESS.to_owned()),
            recognizer,
            synthesizer: kind("synthesis").find(speaks).and_then(name),
        })
    }
}

/// An answer without the marks that nobody wants to hear, and without its code.
pub fn readable(markdown: &str) -> String {
    let mut words = String::new();
    let mut code = false;
    for line in markdown.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            continue;
        }
        let line = line.trim_start_matches(['#', '>']).trim_start();
        let line = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark))
            .unwrap_or(line);
        for word in links(line)
            .replace(['*', '`'], "")
            .replace(['_', '|'], " ")
            .split_whitespace()
        {
            words.push_str(word);
            words.push(' ');
        }
        if words.ends_with(' ') {
            words.pop();
            words.push('\n');
        }
    }
    words.trim().chars().take(MOST_CHARS).collect()
}

/// Leaves only the words of each `[words](address)`.
fn links(line: &str) -> String {
    let mut text = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('[') {
        let link = after
            .split_once("](")
            .and_then(|(words, after)| Some((words, after.split_once(')')?.1)));
        let Some((words, after)) = link.filter(|(words, _)| !words.contains('[')) else {
            text.push_str(before);
            text.push('[');
            rest = after;
            continue;
        };
        text.push_str(before.strip_suffix('!').unwrap_or(before));
        text.push_str(words);
        rest = after;
    }
    text + rest
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn model(name: &str, kind: &str, bytes: u64, installed: bool) -> Value {
        json!({"name": name, "kind": kind, "bytes": bytes, "installed": installed,
            "languages": ["ko", "en"]})
    }

    #[test]
    fn the_best_installed_models_are_chosen() {
        let recognizers = [
            model("small", "recognition", 1, true),
            model("large", "recognition", 9, true),
            model("absent", "recognition", 99, false),
        ];
        let mut answer = json!({"available": true, "models": recognizers});
        let choice = Choice::of(&answer, "ko").unwrap();
        assert_eq!(choice.recognizer, "large");
        assert_eq!(
            (choice.activity.as_str(), choice.tells_speech),
            ("level", false)
        );
        assert_eq!(choice.synthesizer, None);
        assert_eq!(Choice::of(&answer, "fr"), None);
        let models = answer["models"].as_array_mut().unwrap();
        models.push(model("silero", "voice_activity", 1, true));
        models.push(model("voice", "synthesis", 1, true));
        let choice = Choice::of(&answer, "ko").unwrap();
        assert!(choice.tells_speech);
        assert_eq!(choice.synthesizer.as_deref(), Some("voice"));
        answer["available"] = json!(false);
        assert_eq!(Choice::of(&answer, "ko"), None);
    }

    #[test]
    fn marks_and_code_are_not_read_aloud() {
        let answer = "## 제목\n\n- **굵은** [링크](https://a.example) `x`\n\
            ```rust\nlet a = 1;\n```\n![그림](b.png) [1] 배열[0]";
        assert_eq!(readable(answer), "제목\n굵은 링크 x\n그림 [1] 배열[0]");
    }
}
