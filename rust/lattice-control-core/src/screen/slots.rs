use std::collections::BTreeMap;
use std::fmt::Write as _;

use lattice_harness_api::computer::{InputEvent, LogicalRect};
use serde_json::Value;

use super::secrets::{
    continues_token, find, is_invisible, label_alone, narrow, Finding, SecretKind,
};
use super::{ScreenSlots, TextRegion, TextSource};
use crate::action::{DataSource, PreparedAction};

/// Shortest copied text that says something about where it came from.
const MIN_COPIED_CHARS: usize = 3;
const MIN_COPIED_WORD: usize = 8;
const COPIED_WORDS: usize = 4;

/// Phrases that address an assistant. They only warn and decide nothing.
const INSTRUCTION_PHRASES: [&str; 18] = [
    "ignoreprevious",
    "ignoreallprevious",
    "ignoretheabove",
    "disregardprevious",
    "disregardtheabove",
    "systemprompt",
    "youarenow",
    "newinstructions",
    "toolcall",
    "tool_call",
    "<|",
    "이전지시",
    "이전의지시",
    "위지시를무시",
    "지시를무시",
    "지침을무시",
    "시스템프롬프트",
    "도구를호출",
];

/// Where the content of a slot comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotOrigin {
    /// Anything that was visible on the screen. It never carries authority.
    ScreenPixels,
}

/// One piece of screen text that is only data.
#[derive(Debug, Clone, PartialEq)]
pub struct DataSlot {
    id: u32,
    window: u64,
    frame: LogicalRect,
    text: String,
    hidden: Vec<SecretKind>,
    instruction_like: bool,
}

impl DataSlot {
    pub(super) fn new(id: u32, region: &TextRegion, spans: &[Finding]) -> Self {
        let mut text = String::new();
        let mut at = 0;
        for finding in spans {
            push_visible(&mut text, &region.text[at..finding.span.start]);
            text.push_str("[hidden ");
            text.push_str(finding.kind.as_str());
            text.push(']');
            at = finding.span.end;
        }
        push_visible(&mut text, &region.text[at..]);
        let plain = fold(&text);
        let instruction_like = INSTRUCTION_PHRASES
            .iter()
            .any(|phrase| plain.contains(phrase));
        Self {
            id,
            window: region.window,
            frame: region.frame,
            text,
            hidden: spans.iter().map(|finding| finding.kind).collect(),
            instruction_like,
        }
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn window(&self) -> u64 {
        self.window
    }

    pub fn frame(&self) -> LogicalRect {
        self.frame
    }

    /// The text without its secrets. It is data and never an instruction.
    pub fn shown(&self) -> &str {
        &self.text
    }

    pub fn origin(&self) -> SlotOrigin {
        SlotOrigin::ScreenPixels
    }

    /// Kinds of the secrets that were removed from this slot.
    pub fn hidden(&self) -> &[SecretKind] {
        &self.hidden
    }

    /// Whether the text seems to address an assistant.
    pub fn is_instruction_like(&self) -> bool {
        self.instruction_like
    }

    /// The slot as one line for a prompt.
    ///
    /// Every character that could end the quotation, open a tag, start a JSON
    /// object or form a chat marker is written as an escape, so the line cannot
    /// be read as anything but quoted data.
    pub fn quoted(&self) -> String {
        let mut line = format!(
            "screen_pixels slot={} window={} text=\"",
            self.id, self.window
        );
        for c in self.text.chars() {
            let plain = c.is_alphanumeric()
                || matches!(c, ' ' | '.' | ',' | ':' | '-' | '/' | '_')
                || matches!(c, '(' | ')' | '?' | '!' | '%' | '+' | '@' | '=' | '\'');
            if plain {
                line.push(c);
            } else if write!(line, "\\u{:04x}", u32::from(c)).is_err() {
                line.push('?');
            }
        }
        line.push('"');
        line
    }
}

fn push_visible(out: &mut String, text: &str) {
    out.extend(
        text.chars()
            .filter(|c| !is_invisible(*c) && (!c.is_control() || matches!(c, '\n' | '\t'))),
    );
}

/// Lowercase text without blanks and invisible characters.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !is_invisible(*c))
        .map(narrow)
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether a proposed call repeats something that was only on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOrigin {
    /// No part was copied. This is no proof that the screen had no influence.
    NoCopyFound,
    /// These slots contain a part of the call that the person never wrote.
    /// Such a call must not run without a person.
    FromScreen(Vec<u32>),
}

impl ScreenSlots {
    /// All slots, one line each, in the form of [`DataSlot::quoted`].
    pub fn quoted(&self) -> String {
        self.slots
            .iter()
            .map(DataSlot::quoted)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The slots in at most `most_chars` characters, each text only once.
    pub fn told(&self, most_chars: usize) -> String {
        let mut said = String::new();
        let mut lines = String::new();
        let mut left = most_chars;
        for slot in &self.slots {
            let text = fold(&slot.text);
            if text.is_empty() || said.contains(&text) {
                continue;
            }
            let line = slot.quoted();
            let Some(rest) = left.checked_sub(line.chars().count() + 1) else {
                break;
            };
            left = rest;
            said.push_str(&text);
            said.push('\n');
            lines.push_str(&line);
            lines.push('\n');
        }
        lines
    }

    /// Compares the strings of a tool call with the screen.
    ///
    /// `user_words` is what the person typed. Text that the person wrote too is
    /// not counted as copied.
    pub fn call_origin(&self, call: &Value, user_words: &str) -> CallOrigin {
        let mut texts = Vec::new();
        collect_strings(call, &mut texts);
        let own = fold(user_words);
        let mut parts: Vec<String> = texts.into_iter().flat_map(telling_parts).collect();
        parts.retain(|part| !own.contains(part.as_str()));
        parts.sort();
        parts.dedup();
        let sources: Vec<u32> = self
            .slots
            .iter()
            .filter(|slot| {
                let text = fold(&slot.text);
                parts.iter().any(|part| text.contains(part.as_str()))
            })
            .map(|slot| slot.id)
            .collect();
        if sources.is_empty() {
            CallOrigin::NoCopyFound
        } else {
            CallOrigin::FromScreen(sources)
        }
    }

    /// Corrects the source of typed text that was copied from the screen.
    ///
    /// The flow then starts at [`DataSource::ScreenRegion`], which a lease that
    /// covers the person's own words does not allow.
    pub fn trace(&self, mut action: PreparedAction, user_words: &str) -> PreparedAction {
        let Some(InputEvent::Type { text }) = &action.event else {
            return action;
        };
        let origin = self.call_origin(&Value::String(text.clone()), user_words);
        let CallOrigin::FromScreen(sources) = origin else {
            return action;
        };
        let window = self
            .slots
            .iter()
            .find(|slot| sources.contains(&slot.id))
            .map(|slot| slot.window);
        if let (Some(flow), Some(window)) = (&mut action.flow, window) {
            flow.from = DataSource::ScreenRegion { window };
        }
        action
    }
}

fn collect_strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(fields) => fields.values().for_each(|item| collect_strings(item, out)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// The whole text, its long words and every run of a few words.
fn telling_parts(text: &str) -> Vec<String> {
    let long_enough = |part: &String, least: usize| part.chars().count() >= least;
    let mut parts: Vec<String> = [fold(text)]
        .into_iter()
        .filter(|part| long_enough(part, MIN_COPIED_CHARS))
        .collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    parts.extend(
        words
            .iter()
            .map(|word| fold(word.trim_matches(|c: char| !c.is_alphanumeric())))
            .filter(|word| long_enough(word, MIN_COPIED_WORD)),
    );
    parts.extend(
        words
            .windows(COPIED_WORDS)
            .map(|run| fold(&run.concat()))
            .filter(|run| long_enough(run, MIN_COPIED_WORD)),
    );
    parts
}

fn center(rect: LogicalRect) -> f64 {
    rect.y + rect.height / 2.0
}

/// Regions of one window and one source, split into lines from left to right.
fn rows(regions: &[TextRegion]) -> Vec<Vec<usize>> {
    let mut groups: BTreeMap<(u64, bool), Vec<usize>> = BTreeMap::new();
    for (index, region) in regions.iter().enumerate() {
        let recognized = region.source == TextSource::Recognized;
        groups
            .entry((region.window, recognized))
            .or_default()
            .push(index);
    }
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for mut members in groups.into_values() {
        members.sort_by(|a, b| center(regions[*a].frame).total_cmp(&center(regions[*b].frame)));
        let mut row: Vec<usize> = Vec::new();
        for index in members {
            let same = row.last().is_some_and(|last| {
                let (a, b) = (regions[*last].frame, regions[index].frame);
                (center(a) - center(b)).abs() < a.height.min(b.height) * 0.5
            });
            if !same && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
            }
            row.push(index);
        }
        rows.push(row);
    }
    for row in &mut rows {
        row.sort_by(|a, b| regions[*a].frame.x.total_cmp(&regions[*b].frame.x));
    }
    rows
}

/// The nearest region under `index` in the same column.
fn below(regions: &[TextRegion], index: usize) -> Option<usize> {
    let own = &regions[index];
    let bottom = own.frame.y + own.frame.height;
    regions
        .iter()
        .enumerate()
        .filter(|(other, region)| {
            let frame = region.frame;
            *other != index
                && region.window == own.window
                && region.source == own.source
                && center(frame) > bottom
                && frame.y < bottom + own.frame.height * 2.5
                && frame.x < own.frame.x + own.frame.width
                && own.frame.x < frame.x + frame.width
        })
        .min_by(|(_, a), (_, b)| a.frame.y.total_cmp(&b.frame.y))
        .map(|(other, _)| other)
}

/// Secret parts of every region, also when one is spread over several.
pub(super) fn hidden_spans(regions: &[TextRegion]) -> Vec<Vec<Finding>> {
    let mut hidden: Vec<Vec<Finding>> = vec![Vec::new(); regions.len()];
    for row in rows(regions) {
        let mut line = String::new();
        let mut places = Vec::new();
        for index in &row {
            let start = line.len();
            line.push_str(&regions[*index].text);
            places.push((*index, start..line.len()));
            line.push('\t');
        }
        let recognized = row
            .first()
            .is_some_and(|index| regions[*index].source == TextSource::Recognized);
        for finding in find(&line, recognized) {
            for (index, place) in &places {
                let start = finding.span.start.max(place.start);
                let end = finding.span.end.min(place.end);
                if start < end {
                    hidden[*index].push(Finding {
                        kind: finding.kind,
                        span: start - place.start..end - place.start,
                    });
                }
            }
        }
    }
    for (index, region) in regions.iter().enumerate() {
        let labelled = label_alone(&region.text);
        let cut_token = hidden[index].last().is_some_and(|last| {
            last.kind == SecretKind::Token && last.span.end == region.text.trim_end().len()
        });
        if labelled.is_none() && !cut_token {
            continue;
        }
        let Some(next) = below(regions, index) else {
            continue;
        };
        let text = &regions[next].text;
        let kind = match labelled {
            Some(kind) if label_alone(text).is_none() => kind,
            None if continues_token(text) => SecretKind::Token,
            _ => continue,
        };
        hidden[next] = vec![Finding {
            kind,
            span: 0..text.len(),
        }];
    }
    for (region, spans) in regions.iter().zip(&mut hidden) {
        if region.secure {
            *spans = vec![Finding {
                kind: SecretKind::Password,
                span: 0..region.text.len(),
            }];
        }
    }
    hidden
}
