use std::collections::{BTreeMap, HashMap, HashSet};

use lattice_base::runtime::{sha256_bytes, sha256_text};
use serde::{Deserialize, Serialize};

use super::super::hwpx_document::{ChangeKind, ChangedPart, EditError};
use super::super::rewrite;
use super::scan::{is_empty, Item, ItemKind, Paragraph, Range, Run, Track, OBJECT};
use super::{DocxDocument, AUTHOR};

/// One change to a document. `expected` is the text that the change was written for: when the
/// document holds another text, nothing is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DocxPatch {
    /// Gives a paragraph a new text. What stays the same at its start and end is left alone.
    ReplaceText {
        block: String,
        expected: String,
        text: String,
    },
    /// Adds a paragraph that looks like the one before it.
    InsertAfter {
        block: String,
        expected: String,
        text: String,
    },
    DeleteParagraph {
        block: String,
        expected: String,
    },
}

/// What a proposal does to one paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocxChange {
    pub kind: ChangeKind,
    /// The changed paragraph, or for an insertion the one before it.
    pub block: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// A reviewed set of changes. It holds all that is needed to apply exactly these changes later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocxProposal {
    /// SHA-256 of the file that the changes were made for.
    pub base_sha256: String,
    /// The time that the tracked changes carry, in UTC.
    pub at: String,
    pub patches: Vec<DocxPatch>,
    pub changes: Vec<DocxChange>,
    pub parts: Vec<ChangedPart>,
}

/// Bytes of a part that are replaced. An insertion has an empty range.
struct Splice {
    part: usize,
    range: Range,
    text: String,
}

struct Plan<'a> {
    document: &'a DocxDocument,
    at: &'a str,
    next_mark: u32,
    splices: Vec<Splice>,
    changes: Vec<DocxChange>,
    replaced: HashMap<usize, String>,
    deleted: HashSet<usize>,
    inserted: BTreeMap<usize, Vec<String>>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn check_text(text: &str) -> Result<(), EditError> {
    let refused = |ch: &char| {
        (ch.is_control() && !matches!(*ch, '\n' | '\t'))
            || matches!(*ch, OBJECT | '\u{FFFE}' | '\u{FFFF}')
    };
    match text.chars().find(refused) {
        Some(ch) => Err(EditError::InvalidText(ch)),
        None => Ok(()),
    }
}

/// The parts before the first different character and after the last one, in bytes.
fn common(old: &str, new: &str) -> (usize, usize) {
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(old, new)| old == new)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(old, new)| old == new)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    (start, end)
}

/// The elements of a run that show a text.
fn encode(text: &str, element: &str) -> String {
    let mut output = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            output.push_str("<w:br/>");
        }
        for (index, piece) in line.split('\t').enumerate() {
            if index > 0 {
                output.push_str("<w:tab/>");
            }
            if !piece.is_empty() {
                let piece = escape(piece);
                output.push_str(&format!(
                    "<{element} xml:space=\"preserve\">{piece}</{element}>"
                ));
            }
        }
    }
    output
}

fn plain_run(look: &str, content: &str) -> String {
    let look = if look.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{look}</w:rPr>")
    };
    format!("<w:r>{look}{content}</w:r>")
}

impl Plan<'_> {
    fn raw(&self, part: usize, range: Range) -> String {
        String::from_utf8_lossy(&self.document.parts[part].xml[range.0..range.1]).into_owned()
    }

    /// The attributes of a new tracked change.
    fn stamp(&mut self) -> String {
        self.next_mark += 1;
        format!(
            "w:id=\"{}\" w:author=\"{AUTHOR}\" w:date=\"{}\"",
            self.next_mark, self.at
        )
    }

    fn inserted_run(&mut self, look: &str, text: &str) -> String {
        let stamp = self.stamp();
        let run = plain_run(look, &encode(text, "w:t"));
        format!("<w:ins {stamp}>{run}</w:ins>")
    }

    fn splice(&mut self, part: usize, range: Range, text: String) {
        self.splices.push(Splice { part, range, text });
    }

    fn find(&self, id: &str, expected: &str) -> Result<usize, EditError> {
        let index = *self
            .document
            .positions
            .get(id)
            .ok_or_else(|| EditError::UnknownBlock(id.into()))?;
        if self.document.blocks[index].text == expected {
            Ok(index)
        } else {
            Err(EditError::Stale(id.into()))
        }
    }

    fn change(&mut self, kind: ChangeKind, index: usize, after: Option<&str>) {
        let block = &self.document.blocks[index];
        self.changes.push(DocxChange {
            kind,
            block: block.id.clone(),
            before: (kind != ChangeKind::Insert).then(|| block.text.clone()),
            after: after.map(str::to_string),
        });
    }

    fn claim(&self, index: usize) -> Result<(), EditError> {
        if self.replaced.contains_key(&index) || self.deleted.contains(&index) {
            return Err(EditError::Conflict(self.document.blocks[index].id.clone()));
        }
        Ok(())
    }

    fn replace(&mut self, index: usize, new: &str) -> Result<(), EditError> {
        self.claim(index)?;
        let document = self.document;
        let block = &document.blocks[index];
        if block.text == new {
            return Ok(());
        }
        let (start, tail) = common(&block.text, new);
        let range = (start, block.text.len() - tail);
        let middle = &new[start..new.len() - tail];
        check_text(middle)?;
        self.rewrite(&document.paragraphs[index], &block.id, range, middle)?;
        self.replaced.insert(index, new.to_string());
        self.change(ChangeKind::Replace, index, Some(new));
        Ok(())
    }

    /// Removes the text in `range` and puts `middle` in its place.
    fn rewrite(
        &mut self,
        paragraph: &Paragraph,
        id: &str,
        range: Range,
        middle: &str,
    ) -> Result<(), EditError> {
        let mut at = 0;
        let mut runs = Vec::new();
        for run in paragraph
            .runs
            .iter()
            .filter(|run| run.track != Track::Deleted)
        {
            let length: usize = run.items.iter().map(|item| item.text.len()).sum();
            runs.push((run, at));
            at += length;
        }
        let end_of = |run: &Run, from: usize| {
            from + run.items.iter().map(|item| item.text.len()).sum::<usize>()
        };
        if range.0 == range.1 {
            return self.put(paragraph, id, &runs, range.0, middle);
        }
        let mut middle = Some(middle).filter(|text| !text.is_empty());
        for (run, from) in runs {
            if from >= range.1 || end_of(run, from) <= range.0 {
                continue;
            }
            refuse_guarded(run, id)?;
            let text = middle.take();
            self.split(paragraph.part, run, from, range, text, id)?;
        }
        Ok(())
    }

    /// Puts text at a place where nothing is removed. It takes the look of the text before it.
    fn put(
        &mut self,
        paragraph: &Paragraph,
        id: &str,
        runs: &[(&Run, usize)],
        at: usize,
        text: &str,
    ) -> Result<(), EditError> {
        let written = |run: &Run| {
            run.items
                .iter()
                .any(|item| matches!(item.kind, ItemKind::Text | ItemKind::Sign))
        };
        let length = |run: &Run| run.items.iter().map(|item| item.text.len()).sum::<usize>();
        let beside = |(run, from): &&(&Run, usize)| *from <= at && at <= from + length(run);
        let mut refused = None;
        let near = runs.iter().filter(beside);
        let mut candidates: Vec<&(&Run, usize)> = near.filter(|(run, _)| written(run)).collect();
        candidates.sort_by_key(|(_, from)| *from == at);
        for (run, from) in candidates {
            match refuse_guarded(run, id) {
                Ok(()) => return self.split(paragraph.part, run, *from, (at, at), Some(text), id),
                Err(error) => refused = Some(error),
            }
        }
        if let Some(error) = refused {
            return Err(error);
        }
        let look = paragraph
            .properties
            .as_ref()
            .map_or("", |held| held.mark_look.as_str());
        let after = runs
            .iter()
            .rfind(|(run, from)| from + length(run) <= at && run.track == Track::None);
        let inserted = self.inserted_run(look, text);
        match after {
            Some((run, _)) if !run.field => {
                self.splice(paragraph.part, (run.xml.1, run.xml.1), inserted);
                Ok(())
            }
            Some(_) => Err(EditError::CrossesObject(id.into())),
            None if runs.is_empty() => {
                self.into_empty(paragraph, inserted);
                Ok(())
            }
            None => Err(EditError::NoTextPlace(id.into())),
        }
    }

    fn into_empty(&mut self, paragraph: &Paragraph, content: String) {
        let xml = &self.document.parts[paragraph.part].xml;
        if is_empty(xml, paragraph.open) {
            let tag = self.raw(paragraph.part, (paragraph.xml.0, paragraph.open));
            let tag = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
            self.splice(
                paragraph.part,
                paragraph.xml,
                format!("{tag}>{content}</w:p>"),
            );
        } else {
            self.splice(paragraph.part, (paragraph.close, paragraph.close), content);
        }
    }

    /// Writes a run again, in the parts before, inside and after `range`.
    fn split(
        &mut self,
        part: usize,
        run: &Run,
        from: usize,
        range: Range,
        new: Option<&str>,
        id: &str,
    ) -> Result<(), EditError> {
        let tag = self.raw(part, (run.xml.0, run.open));
        let properties = run
            .properties
            .map(|range| self.raw(part, range))
            .unwrap_or_default();
        let whole = |content: &str| {
            if content.is_empty() {
                String::new()
            } else {
                format!("{tag}{properties}{content}</w:r>")
            }
        };
        let (mut before, mut gone, mut after) = (String::new(), String::new(), String::new());
        let mut at = from;
        for item in &run.items {
            let place = (at, at + item.text.len());
            at = place.1;
            let cut = (
                range.0.clamp(place.0, place.1),
                range.1.clamp(place.0, place.1),
            );
            if cut.0 == cut.1 {
                let side = if place.0 >= range.1 && place.1 > range.0 {
                    &mut after
                } else if place.1 <= range.0 {
                    &mut before
                } else {
                    self.halve(part, item, cut.0 - place.0, (&mut before, &mut after));
                    continue;
                };
                side.push_str(&self.raw(part, item.xml));
                continue;
            }
            match item.kind {
                ItemKind::Object => return Err(EditError::CrossesObject(id.into())),
                ItemKind::Text => {
                    let text = &item.text;
                    before.push_str(&encode(&text[..cut.0 - place.0], "w:t"));
                    gone.push_str(&encode(
                        &text[cut.0 - place.0..cut.1 - place.0],
                        "w:delText",
                    ));
                    after.push_str(&encode(&text[cut.1 - place.0..], "w:t"));
                }
                ItemKind::Sign | ItemKind::Silent => gone.push_str(&self.raw(part, item.xml)),
            }
        }
        let own = run.track == Track::Own;
        let mut output = whole(&before);
        if !own && !gone.is_empty() {
            let stamp = self.stamp();
            output.push_str(&format!("<w:del {stamp}>{}</w:del>", whole(&gone)));
        }
        if let Some(text) = new {
            if own {
                output.push_str(&plain_run(&run.look, &encode(text, "w:t")));
            } else {
                output.push_str(&self.inserted_run(&run.look, text));
            }
        }
        output.push_str(&whole(&after));
        self.splice(part, run.xml, output);
        Ok(())
    }

    /// Cuts a text in two at a place inside it.
    fn halve(&self, part: usize, item: &Item, at: usize, sides: (&mut String, &mut String)) {
        if item.kind == ItemKind::Text {
            sides.0.push_str(&encode(&item.text[..at], "w:t"));
            sides.1.push_str(&encode(&item.text[at..], "w:t"));
        } else {
            sides.0.push_str(&self.raw(part, item.xml));
        }
    }

    fn insert(&mut self, index: usize, text: &str) -> Result<(), EditError> {
        check_text(text)?;
        if self.deleted.contains(&index) {
            return Err(EditError::Conflict(self.document.blocks[index].id.clone()));
        }
        self.inserted.entry(index).or_default().push(text.into());
        self.change(ChangeKind::Insert, index, Some(text));
        Ok(())
    }

    /// Writes the new paragraphs after one paragraph.
    ///
    /// The mark of each new paragraph is an insertion, so rejecting it joins nothing. The last
    /// paragraph of a body or cell has nothing after it: there the marks move up by one.
    fn new_paragraphs(&mut self, index: usize, texts: &[String]) -> Result<(), EditError> {
        let document = self.document;
        let paragraph = &document.paragraphs[index];
        let last = !document.paragraphs[index + 1..]
            .iter()
            .any(|next| (next.part, next.container) == (paragraph.part, paragraph.container));
        let properties = paragraph.properties.clone().unwrap_or_default();
        if last {
            if properties.section {
                return Err(EditError::NoTextPlace(document.blocks[index].id.clone()));
            }
            self.mark(paragraph, "ins", &document.blocks[index].id)?;
        }
        let look = paragraph
            .runs
            .iter()
            .rfind(|run| run.track != Track::Deleted && !run.items.is_empty())
            .map_or(properties.mark_look.as_str(), |run| run.look.as_str());
        let mut output = String::new();
        for (number, text) in texts.iter().enumerate() {
            let mark = if last && number + 1 == texts.len() {
                String::new()
            } else {
                format!("<w:ins {}/>", self.stamp())
            };
            let mark = format!("{mark}{}", properties.mark_look);
            let mark = if mark.is_empty() {
                String::new()
            } else {
                format!("<w:rPr>{mark}</w:rPr>")
            };
            let run = if text.is_empty() {
                String::new()
            } else {
                self.inserted_run(look, text)
            };
            output.push_str(&format!(
                "<w:p><w:pPr>{}{mark}</w:pPr>{run}</w:p>",
                properties.look
            ));
        }
        self.splice(paragraph.part, (paragraph.xml.1, paragraph.xml.1), output);
        Ok(())
    }

    /// Records that the end of a paragraph is new or goes away.
    fn mark(&mut self, paragraph: &Paragraph, name: &str, id: &str) -> Result<(), EditError> {
        if paragraph.mark != Track::None {
            return Err(EditError::Tracked(id.into()));
        }
        let mark = format!("<w:{name} {}/>", self.stamp());
        let part = paragraph.part;
        let xml = &self.document.parts[part].xml;
        let Some(held) = &paragraph.properties else {
            let content = format!("<w:pPr><w:rPr>{mark}</w:rPr></w:pPr>");
            if is_empty(xml, paragraph.open) {
                self.into_empty(paragraph, content);
            } else {
                self.splice(part, (paragraph.open, paragraph.open), content);
            }
            return Ok(());
        };
        let (range, content) = match held.mark {
            Some((whole, open)) if is_empty(xml, open) => (whole, format!("<w:rPr>{mark}</w:rPr>")),
            Some((_, open)) => ((open, open), mark),
            None if held.empty => (held.xml, format!("<w:pPr><w:rPr>{mark}</w:rPr></w:pPr>")),
            None => (
                (held.mark_place, held.mark_place),
                format!("<w:rPr>{mark}</w:rPr>"),
            ),
        };
        self.splice(part, range, content);
        Ok(())
    }

    fn delete(&mut self, index: usize) -> Result<(), EditError> {
        self.claim(index)?;
        let document = self.document;
        let block = &document.blocks[index];
        let paragraph = &document.paragraphs[index];
        let fixed =
            |run: &Run| run.field || run.items.iter().any(|item| item.kind == ItemKind::Object);
        let section = paragraph
            .properties
            .as_ref()
            .is_some_and(|held| held.section);
        if section || paragraph.runs.iter().any(fixed) || self.inserted.contains_key(&index) {
            return Err(EditError::NotRemovable(block.id.clone()));
        }
        let own = paragraph.mark == Track::Own
            && paragraph.runs.iter().all(|run| run.track == Track::Own);
        if own {
            self.splice(paragraph.part, paragraph.xml, String::new());
        } else {
            self.mark(paragraph, "del", &block.id)?;
            if !block.text.is_empty() {
                self.rewrite(paragraph, &block.id, (0, block.text.len()), "")?;
            }
        }
        self.deleted.insert(index);
        self.change(ChangeKind::Delete, index, None);
        Ok(())
    }

    /// Every element that holds paragraphs must keep its last one.
    fn check_containers(&self) -> Result<(), EditError> {
        let paragraphs = &self.document.paragraphs;
        let place = |index: usize| (paragraphs[index].part, paragraphs[index].container);
        let mut followed = HashSet::new();
        for index in (0..paragraphs.len()).rev() {
            if !self.deleted.contains(&index) {
                followed.insert(place(index));
            } else if !followed.contains(&place(index)) {
                let id = self.document.blocks[index].id.clone();
                return Err(EditError::NotRemovable(id));
            }
        }
        Ok(())
    }

    /// The new XML of each changed part.
    fn parts(&mut self) -> Result<BTreeMap<usize, Vec<u8>>, EditError> {
        self.splices
            .sort_by_key(|splice| (splice.part, splice.range));
        let mut output = BTreeMap::new();
        for splices in self.splices.chunk_by(|left, right| left.part == right.part) {
            let part = splices[0].part;
            let xml = &self.document.parts[part].xml;
            let mut new = Vec::with_capacity(xml.len());
            let mut at = 0;
            for splice in splices {
                let kept = xml.get(at..splice.range.0).ok_or(EditError::OtherResult)?;
                new.extend_from_slice(kept);
                new.extend_from_slice(splice.text.as_bytes());
                at = splice.range.1;
            }
            new.extend_from_slice(&xml[at..]);
            output.insert(part, new);
        }
        Ok(output)
    }

    /// The texts that all paragraphs must have afterwards.
    fn expected(&self) -> Vec<&str> {
        let mut texts = Vec::new();
        for (index, block) in self.document.blocks.iter().enumerate() {
            if !self.deleted.contains(&index) {
                let new = self.replaced.get(&index);
                texts.push(new.map_or(block.text.as_str(), String::as_str));
            }
            let added = self.inserted.get(&index).into_iter().flatten();
            texts.extend(added.map(String::as_str));
        }
        texts
    }
}

/// A run that belongs to a field or to the open change of another person stays as it is.
fn refuse_guarded(run: &Run, id: &str) -> Result<(), EditError> {
    if run.field {
        return Err(EditError::CrossesObject(id.into()));
    }
    if run.track == Track::Other {
        return Err(EditError::Tracked(id.into()));
    }
    Ok(())
}

impl DocxDocument {
    fn plan(&self, patches: &[DocxPatch], at: &str) -> Result<(DocxProposal, Vec<u8>), EditError> {
        if !at
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-:.+".contains(&byte))
        {
            return Err(EditError::OtherResult);
        }
        let mut plan = Plan {
            document: self,
            at,
            next_mark: self.last_mark,
            splices: Vec::new(),
            changes: Vec::new(),
            replaced: HashMap::new(),
            deleted: HashSet::new(),
            inserted: BTreeMap::new(),
        };
        for patch in patches {
            match patch {
                DocxPatch::ReplaceText {
                    block,
                    expected,
                    text,
                } => {
                    let index = plan.find(block, expected)?;
                    plan.replace(index, text)?;
                }
                DocxPatch::InsertAfter {
                    block,
                    expected,
                    text,
                } => {
                    let index = plan.find(block, expected)?;
                    plan.insert(index, text)?;
                }
                DocxPatch::DeleteParagraph { block, expected } => {
                    let index = plan.find(block, expected)?;
                    plan.delete(index)?;
                }
            }
        }
        plan.check_containers()?;
        for (index, texts) in plan.inserted.clone() {
            plan.new_paragraphs(index, &texts)?;
        }
        let parts = plan.parts()?;
        let changed = parts
            .iter()
            .map(|(index, xml)| ChangedPart {
                name: self.parts[*index].name.clone(),
                before_sha256: sha256_bytes(&self.parts[*index].xml),
                after_sha256: sha256_bytes(xml),
            })
            .collect();
        let bytes = if parts.is_empty() {
            self.bytes.clone()
        } else {
            let parts: HashMap<&str, &[u8]> = parts
                .iter()
                .map(|(index, xml)| (self.parts[*index].name.as_str(), xml.as_slice()))
                .collect();
            rewrite::package(&self.bytes, &parts)?
        };
        self.check(&plan, &bytes)?;
        let proposal = DocxProposal {
            base_sha256: self.sha256.clone(),
            at: at.to_string(),
            patches: patches.to_vec(),
            changes: plan.changes,
            parts: changed,
        };
        Ok((proposal, bytes))
    }

    /// Reads the result again: it must have the new texts, and the old document when its tracked
    /// changes are taken back.
    fn check(&self, plan: &Plan<'_>, bytes: &[u8]) -> Result<(), EditError> {
        let result = Self::open(bytes)?;
        let texts = result.blocks.iter().map(|block| block.text.as_str());
        if texts.eq(plan.expected()) && result.originals == self.originals {
            Ok(())
        } else {
            Err(EditError::OtherResult)
        }
    }

    /// Works out what patches would do, without changing anything. `at` is the time for the
    /// tracked changes.
    ///
    /// All patches address the paragraphs of this document, not of a result in between.
    pub fn propose(&self, patches: &[DocxPatch], at: &str) -> Result<DocxProposal, EditError> {
        self.plan(patches, at).map(|(proposal, _)| proposal)
    }

    /// Applies a proposal and gives the new file.
    ///
    /// Refuses another document than the one the proposal was made for, and a proposal whose
    /// patches do not give exactly the reviewed changes.
    pub fn apply(&self, proposal: &DocxProposal) -> Result<Vec<u8>, EditError> {
        if proposal.base_sha256 != self.sha256 {
            return Err(EditError::OtherDocument);
        }
        let (again, bytes) = self.plan(&proposal.patches, &proposal.at)?;
        if again == *proposal {
            Ok(bytes)
        } else {
            Err(EditError::OtherResult)
        }
    }
}

impl DocxProposal {
    /// A hash of the whole proposal, which an approval can be bound to.
    pub fn sha256(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self).map(|text| sha256_text(&text))
    }
}
