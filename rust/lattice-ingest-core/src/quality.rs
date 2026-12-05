use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

pub const QUALITY_HIGH_THRESHOLD: f64 = 0.7;
pub const QUALITY_LOW_THRESHOLD: f64 = 0.4;
pub const QUALITY_LOW_WARNING: &str = "추출 품질이 낮습니다 — 원문 확인을 권장합니다.";
pub const CAPTURE_SUGGESTIONS_THIN: [&str; 3] = ["recapture", "paste_manually", "highlight_source"];

const WEB_SOURCE_TYPES: [&str; 2] = ["web_url", "browser_tab"];
const BOILERPLATE_STRIP: &[char] = &[' ', '.', ':', '>', '|', '•', '·', '-', '–', '—', '*'];
const BOILERPLATE_LINE_MARKERS: &[&str] = &[
    "home",
    "menu",
    "nav",
    "navigation",
    "login",
    "log in",
    "sign in",
    "sign up",
    "register",
    "subscribe",
    "search",
    "about",
    "about us",
    "contact",
    "contact us",
    "privacy policy",
    "terms of service",
    "cookie policy",
    "accept cookies",
    "accept all cookies",
    "share",
    "skip to content",
    "copyright",
    "all rights reserved",
    "sitemap",
    "back to top",
    "footer",
    "read more",
    "next",
    "previous",
];
const SENTENCE_MARKS: [char; 7] = ['.', '!', '?', '…', '。', '！', '？'];

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExtractionQuality {
    pub score: f64,
    pub level: String,
    pub reasons: Vec<String>,
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

pub fn quality_level(score: f64) -> &'static str {
    if score >= QUALITY_HIGH_THRESHOLD {
        "high"
    } else if score >= QUALITY_LOW_THRESHOLD {
        "medium"
    } else {
        "low"
    }
}

fn py_splitlines(text: &str) -> Vec<&str> {
    text.split(|c: char| {
        matches!(
            c,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
    })
    .collect()
}

fn score_diversity(sample: &str, lines: &[&str], words: &[&str], reasons: &mut Vec<String>) -> f64 {
    let mut factor = 1.0;
    let distinct: HashSet<char> = sample.to_lowercase().chars().collect();
    if distinct.len() < 10 {
        factor *= 0.2;
        reasons.push("low_character_diversity".into());
    } else if distinct.len() < 20 {
        factor *= 0.7;
    }
    if lines.len() >= 6 {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for line in lines {
            *counts.entry(line).or_default() += 1;
        }
        let top = counts.values().copied().max().unwrap_or(0);
        if top >= 3.max(lines.len() / 4) {
            factor *= 0.5;
            reasons.push("repetitive_lines".into());
        }
    }
    if words.len() >= 30 {
        let unique: HashSet<String> = words.iter().map(|word| word.to_lowercase()).collect();
        if (unique.len() as f64) / (words.len() as f64) < 0.25 {
            factor *= 0.5;
            reasons.push("repetitive_words".into());
        }
    }
    factor
}

fn score_cleanliness(
    raw: &str,
    lines: &[&str],
    source_type: Option<&str>,
    reasons: &mut Vec<String>,
) -> f64 {
    let mut factor = 1.0;
    let total = raw.chars().count().max(1);
    let spaces = raw.chars().filter(|c| c.is_whitespace()).count();
    if spaces as f64 / total as f64 > 0.45 {
        factor *= 0.6;
        reasons.push("high_whitespace_ratio".into());
    }
    if lines.len() >= 8 {
        let short = lines
            .iter()
            .filter(|line| line.split_whitespace().count() <= 3)
            .count();
        if short as f64 / lines.len() as f64 > 0.6 {
            factor *= 0.6;
            reasons.push("fragmented_lines".into());
        }
    }
    let hits = lines
        .iter()
        .filter(|line| {
            let lowered = line.to_lowercase();
            BOILERPLATE_LINE_MARKERS.contains(&lowered.trim_matches(BOILERPLATE_STRIP))
        })
        .count();
    if !lines.is_empty() && hits >= 3 && hits as f64 / lines.len() as f64 > 0.2 {
        factor *= 0.35;
        let web = source_type
            .map(str::to_lowercase)
            .is_some_and(|kind| WEB_SOURCE_TYPES.contains(&kind.as_str()));
        reasons.push(
            if web {
                "nav_menu_remnants"
            } else {
                "boilerplate_markers"
            }
            .into(),
        );
    }
    factor
}

fn upstream_score(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    Some(parsed.clamp(0.0, 1.0))
}

pub fn assess_extraction_quality(
    text: Option<&str>,
    source_type: Option<&str>,
    upstream_confidence: Option<&Value>,
) -> ExtractionQuality {
    if let Some(score) = upstream_confidence.and_then(upstream_score) {
        return ExtractionQuality {
            score: round4(score),
            level: quality_level(score).into(),
            reasons: vec!["upstream_confidence".into()],
        };
    }
    let raw = text.unwrap_or("");
    let stripped = raw.trim();
    if stripped.is_empty() {
        return ExtractionQuality {
            score: 0.0,
            level: "low".into(),
            reasons: vec!["empty_text".into()],
        };
    }
    let mut reasons = Vec::new();
    let length = stripped.chars().count();
    let sample: String = stripped.chars().take(4000).collect();
    let lines: Vec<&str> = py_splitlines(stripped)
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let words: Vec<&str> = stripped.split_whitespace().collect();
    let length_factor = if length < 40 {
        reasons.push("very_short_text".into());
        0.35
    } else if length < 120 {
        reasons.push("short_text".into());
        0.6
    } else if length < 300 {
        0.85
    } else {
        1.0
    };
    let marks = sample
        .chars()
        .filter(|c| SENTENCE_MARKS.contains(c))
        .count();
    let structure_factor = if marks > 0 {
        1.0
    } else if length < 200 {
        0.75
    } else {
        reasons.push("no_sentence_structure".into());
        0.45
    };
    let diversity = score_diversity(&sample, &lines, &words, &mut reasons);
    let cleanliness = score_cleanliness(raw, &lines, source_type, &mut reasons);
    let score = (length_factor * structure_factor * diversity * cleanliness).clamp(0.0, 1.0);
    if reasons.is_empty() {
        reasons.push("clean_extraction".into());
    }
    ExtractionQuality {
        score: round4(score),
        level: quality_level(score).into(),
        reasons,
    }
}

fn reason_label(code: &str) -> Option<&'static str> {
    Some(match code {
        "empty_text" => "추출된 본문이 비어 있습니다",
        "very_short_text" => "추출된 본문이 매우 짧습니다",
        "short_text" => "추출된 본문이 짧습니다",
        "no_sentence_structure" => "문장 구조가 거의 없습니다",
        "low_character_diversity" => "반복 문자가 대부분입니다",
        "repetitive_lines" => "같은 줄이 반복됩니다",
        "repetitive_words" => "같은 단어가 반복됩니다",
        "high_whitespace_ratio" => "공백이 지나치게 많습니다",
        "fragmented_lines" => "줄이 잘게 조각나 있습니다",
        "nav_menu_remnants" => "메뉴/내비게이션 잔여물이 많습니다",
        "boilerplate_markers" => "상용구 텍스트가 많습니다",
        "no_extracted_text" => "추출된 텍스트가 없습니다",
        _ => return None,
    })
}

pub fn capture_quality_verdict(quality: Option<&ExtractionQuality>) -> Value {
    let Some(quality) = quality else {
        return json!({
            "status": "thin",
            "reason": reason_label("no_extracted_text"),
            "reason_codes": ["no_extracted_text"],
            "suggestions": CAPTURE_SUGGESTIONS_THIN,
            "score": null,
            "level": null,
        });
    };
    let thin = quality.level == "low";
    let reason = thin.then(|| {
        let labeled: Vec<&str> = quality
            .reasons
            .iter()
            .filter_map(|code| reason_label(code))
            .collect();
        if labeled.is_empty() {
            QUALITY_LOW_WARNING.to_string()
        } else {
            labeled.join("; ")
        }
    });
    json!({
        "status": if thin { "thin" } else { "ok" },
        "reason": reason,
        "reason_codes": if thin { quality.reasons.clone() } else { Vec::new() },
        "suggestions": if thin { CAPTURE_SUGGESTIONS_THIN.to_vec() } else { Vec::new() },
        "score": quality.score,
        "level": (!quality.level.is_empty()).then(|| quality.level.clone()),
    })
}

pub fn content_hash_text(text: &str) -> String {
    lattice_base::runtime::sha256_bytes(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_matches_the_retired_python_scorer_case_for_case() {
        let raw = include_str!("../../fixtures/ingest/quality_reference.json");
        let reference: Value = serde_json::from_str(raw).expect("fixture");
        let cases = reference["cases"].as_array().expect("cases");
        assert!(cases.len() >= 15);
        for case in cases {
            let text = case["text"].as_str();
            let quality = if case["quality"].is_null() {
                None
            } else {
                let upstream = (!case["upstream"].is_null()).then_some(&case["upstream"]);
                let ours = assess_extraction_quality(text, case["source_type"].as_str(), upstream);
                let theirs: ExtractionQuality =
                    serde_json::from_value(case["quality"].clone()).expect("quality");
                assert_eq!(ours.reasons, theirs.reasons, "{case}");
                assert_eq!(ours.level, theirs.level, "{case}");
                assert!((ours.score - theirs.score).abs() < 1e-9, "{case}");
                Some(ours)
            };
            assert_eq!(
                capture_quality_verdict(quality.as_ref()),
                case["verdict"],
                "{case}"
            );
            assert_eq!(
                content_hash_text(text.unwrap_or("")),
                case["hash"].as_str().unwrap_or("")
            );
        }
    }
}
