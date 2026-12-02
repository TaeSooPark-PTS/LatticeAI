use lattice_harness_api::perception::{BoundingBox, LayoutChar, TextLine};

pub const X_TOLERANCE: f32 = 3.0;
pub const Y_TOLERANCE: f32 = 3.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub bbox: BoundingBox,
}

pub fn cluster_indices(values: &[f32], tolerance: f32) -> Vec<usize> {
    let mut unique: Vec<f32> = values.to_vec();
    unique.sort_by(f32::total_cmp);
    unique.dedup();
    let mut cluster_of: Vec<(f32, usize)> = Vec::with_capacity(unique.len());
    let mut cluster = 0usize;
    let mut last: Option<f32> = None;
    for value in unique {
        if let Some(previous) = last {
            if value > previous + tolerance {
                cluster += 1;
            }
        }
        cluster_of.push((value, cluster));
        last = Some(value);
    }
    values
        .iter()
        .map(|value| {
            cluster_of
                .binary_search_by(|(probe, _)| probe.total_cmp(value))
                .map(|index| cluster_of[index].1)
                .unwrap_or(0)
        })
        .collect()
}

pub fn cluster_by<T: Clone>(items: &[T], key: impl Fn(&T) -> f32, tolerance: f32) -> Vec<Vec<T>> {
    if items.is_empty() {
        return Vec::new();
    }
    let keys: Vec<f32> = items.iter().map(&key).collect();
    let clusters = cluster_indices(&keys, tolerance);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|index| clusters[*index]);
    let mut out: Vec<Vec<T>> = Vec::new();
    let mut current: Option<usize> = None;
    for index in order {
        if current != Some(clusters[index]) {
            out.push(Vec::new());
            current = Some(clusters[index]);
        }
        if let Some(group) = out.last_mut() {
            group.push(items[index].clone());
        }
    }
    out
}

fn begins_new_word(previous: &LayoutChar, current: &LayoutChar) -> bool {
    current.bbox.x0 < previous.bbox.x0
        || current.bbox.x0 > previous.bbox.x1 + X_TOLERANCE
        || (current.bbox.top - previous.bbox.top).abs() > Y_TOLERANCE
}

fn merge(chars: &[LayoutChar]) -> Option<Word> {
    let first = chars.first()?;
    let mut bbox = first.bbox;
    let mut text = String::new();
    for c in chars {
        bbox = bbox.union(&c.bbox);
        text.push_str(&c.text);
    }
    Some(Word { text, bbox })
}

pub fn extract_words(chars: &[LayoutChar]) -> Vec<Word> {
    let mut words = Vec::new();
    for mut line in cluster_by(chars, |c| c.bbox.top, Y_TOLERANCE) {
        line.sort_by(|a, b| {
            a.bbox
                .x0
                .total_cmp(&b.bbox.x0)
                .then(a.bbox.x1.total_cmp(&b.bbox.x1))
        });
        let mut current: Vec<LayoutChar> = Vec::new();
        for c in line {
            if c.text.chars().all(char::is_whitespace) {
                words.extend(merge(&current));
                current.clear();
                continue;
            }
            if let Some(previous) = current.last() {
                if begins_new_word(previous, &c) {
                    words.extend(merge(&current));
                    current.clear();
                }
            }
            current.push(c);
        }
        words.extend(merge(&current));
    }
    words
}

pub fn lines_from_words(words: &[Word]) -> Vec<TextLine> {
    cluster_by(words, |word| word.bbox.top, Y_TOLERANCE)
        .into_iter()
        .filter_map(|line| {
            let first = line.first()?;
            let bbox = line
                .iter()
                .fold(first.bbox, |acc, word| acc.union(&word.bbox));
            let text = line
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            Some(TextLine { text, bbox })
        })
        .collect()
}

pub fn extract_text(chars: &[LayoutChar]) -> String {
    lines_from_words(&extract_words(chars))
        .into_iter()
        .map(|line| line.text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn ch(text: &str, x0: f32, top: f32, width: f32) -> LayoutChar {
        LayoutChar {
            text: text.to_string(),
            bbox: BoundingBox {
                x0,
                top,
                x1: x0 + width,
                bottom: top + 10.0,
            },
            font_size: 10.0,
        }
    }

    pub(crate) fn word_chars(word: &str, x0: f32, top: f32) -> Vec<LayoutChar> {
        word.chars()
            .enumerate()
            .map(|(index, c)| ch(&c.to_string(), x0 + index as f32 * 5.0, top, 5.0))
            .collect()
    }

    #[test]
    fn clustering_chains_values_within_tolerance() {
        assert_eq!(
            cluster_indices(&[10.0, 12.0, 14.5, 30.0, 10.0], 3.0),
            vec![0, 0, 0, 1, 0]
        );
        assert!(cluster_indices(&[], 3.0).is_empty());
    }

    #[test]
    fn words_split_on_gaps_blanks_and_lines() {
        let mut chars = word_chars("Hello", 10.0, 100.0);
        chars.push(ch(" ", 35.0, 100.0, 2.0));
        chars.extend(word_chars("World", 37.0, 100.5));
        chars.extend(word_chars("far", 120.0, 101.0));
        chars.extend(word_chars("Next", 10.0, 120.0));
        let words = extract_words(&chars);
        let texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(texts, vec!["Hello", "World", "far", "Next"]);
        assert_eq!(extract_text(&chars), "Hello World far\nNext");
    }

    #[test]
    fn out_of_order_chars_are_sorted_within_a_line() {
        let mut chars = word_chars("ab", 50.0, 10.0);
        chars.extend(word_chars("xy", 10.0, 10.0));
        assert_eq!(extract_text(&chars), "xy ab");
        assert_eq!(extract_text(&[]), "");
    }
}
