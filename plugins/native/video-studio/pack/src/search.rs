//! Finds scenes by words, also when the word has another ending or a small mistake.

use serde::Serialize;

use crate::index::Scene;

/// A pair of letters counts this much less than the whole word.
const PART: f64 = 0.6;
/// More than this share of the letter pairs has to agree.
const LEAST_ALIKE: f64 = 0.5;
/// A picture says less about a scene than what is spoken in it.
const SEEN: f64 = 0.8;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    /// Number of the scene, from 0.
    pub scene: usize,
    pub score: f64,
    pub start_frame: u64,
    pub start_pts: i64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub key_frame: u64,
    pub key_pts: i64,
    pub text: String,
}

type Word = Vec<char>;

fn words(text: &str) -> Vec<Word> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.chars().flat_map(char::to_lowercase).collect())
        .collect()
}

/// How well `word` answers `wanted`, from 0 to 1.
///
/// Korean words take endings, so a word that begins with the wanted one is as good as equal.
fn alike(wanted: &[char], word: &[char]) -> f64 {
    if word == wanted {
        return 1.0;
    }
    if word.starts_with(wanted) {
        return 0.95;
    }
    let common = wanted.iter().zip(word).take_while(|(a, b)| a == b).count();
    if common >= 2 && common + 2 >= wanted.len() {
        return 0.8;
    }
    if wanted.len() >= 2 && word.windows(wanted.len()).any(|part| part == wanted) {
        return 0.75;
    }
    if wanted.len() < 3 {
        return 0.0;
    }
    let pairs = wanted.windows(2).count();
    let found = wanted
        .windows(2)
        .filter(|pair| word.windows(2).any(|other| other == *pair))
        .count();
    let share = found as f64 / pairs as f64;
    if share > LEAST_ALIKE {
        share * PART
    } else {
        0.0
    }
}

fn found_in(wanted: &[char], words: &[Word]) -> f64 {
    words
        .iter()
        .map(|word| alike(wanted, word))
        .fold(0.0, f64::max)
}

/// The best scenes first. Words that few scenes have count more.
pub fn search(scenes: &[Scene], query: &str, limit: usize) -> Vec<Hit> {
    let wanted = words(query);
    let texts: Vec<(Vec<Word>, Vec<Word>)> = scenes
        .iter()
        .map(|scene| {
            let shows = scene.shows.as_deref().unwrap_or_default();
            (words(&scene.text), words(shows))
        })
        .collect();
    let scores: Vec<Vec<f64>> = wanted
        .iter()
        .map(|word| {
            texts
                .iter()
                .map(|(said, seen)| found_in(word, said).max(SEEN * found_in(word, seen)))
                .collect()
        })
        .collect();
    let weights: Vec<f64> = scores
        .iter()
        .map(|scores| {
            let holding = scores.iter().filter(|score| **score > 0.0).count();
            (1.0 + scenes.len() as f64 / (1.0 + holding as f64)).ln()
        })
        .collect();
    let total: f64 = weights.iter().sum();
    let mut hits: Vec<Hit> = scenes
        .iter()
        .enumerate()
        .filter_map(|(number, scene)| {
            let sum: f64 = scores
                .iter()
                .zip(&weights)
                .map(|(scores, weight)| scores[number] * weight)
                .sum();
            let score = (sum / total.max(f64::MIN_POSITIVE) * 1_000.0).round() / 1_000.0;
            (score > 0.0).then(|| Hit {
                scene: number,
                score,
                start_frame: scene.start_frame,
                start_pts: scene.start_pts,
                start_ms: scene.start_ms,
                end_ms: scene.end_ms,
                key_frame: scene.key_frame,
                key_pts: scene.key_pts,
                text: scene.text.chars().take(300).collect(),
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.scene.cmp(&b.scene)));
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(text: &str, shows: Option<&str>) -> Scene {
        Scene {
            start_frame: 0,
            end_frame: 1,
            start_pts: 0,
            end_pts: 1,
            start_ms: 0,
            end_ms: 1,
            key_frame: 0,
            key_pts: 0,
            picture: None,
            text: text.into(),
            shows: shows.map(Into::into),
        }
    }

    fn order(query: &str) -> Vec<usize> {
        let scenes = [
            scene("오늘은 예산 회의를 시작하겠습니다.", None),
            scene("다음 달 예산은 삼천만 원입니다.", Some("막대 그래프")),
            scene("점심은 김치찌개로 할까요?", Some("a red car on a street")),
            scene("The deployment failed twice.", None),
        ];
        search(&scenes, query, 10)
            .iter()
            .map(|hit| hit.scene)
            .collect()
    }

    #[test]
    fn korean_endings_and_pictures_are_found() {
        assert_eq!(order("회의"), [0]);
        assert_eq!(order("예산 회의"), [0, 1]);
        assert_eq!(order("김치찌게"), [2]);
        assert_eq!(order("그래프"), [1]);
        assert_eq!(order("빨간 자동차"), Vec::<usize>::new());
        assert_eq!(order("RED car"), [2]);
        assert_eq!(order("deploy"), [3]);
        assert_eq!(order("  ...  "), Vec::<usize>::new());
    }
}
