//! Turns a text edit of a Word document into changes of its paragraphs.

use lattice_agent::tools::formats::TextEdit;
use lattice_ingest_pipeline::{DocxBlock, DocxDocument, DocxPatch};

/// What stands between two paragraphs in the text that the agent reads.
const BREAK: &str = "\n\n";

/// A place that `old_string` covers: consecutive paragraphs, and what they hold afterwards.
struct Place<'a> {
    blocks: Vec<&'a DocxBlock>,
    after: Vec<String>,
}

fn paragraphs(text: &str) -> Vec<String> {
    text.split(BREAK)
        .map(|piece| piece.trim_matches('\n'))
        .filter(|piece| !piece.is_empty())
        .map(str::to_owned)
        .collect()
}

fn inside_paragraphs<'a>(
    document: &'a DocxDocument,
    edit: TextEdit<'_>,
) -> (usize, Vec<Place<'a>>) {
    let mut found = 0;
    let mut places = Vec::new();
    for block in document.blocks() {
        let count = block.text.matches(edit.old).count();
        if count > 0 {
            found += count;
            places.push(Place {
                blocks: vec![block],
                after: paragraphs(&block.text.replace(edit.old, edit.new)),
            });
        }
    }
    (found, places)
}

/// The places where `old_string` runs over several paragraphs. Empty ones are not shown to the
/// agent, so they do not count.
fn across_paragraphs<'a>(document: &'a DocxDocument, edit: TextEdit<'_>) -> Vec<Place<'a>> {
    let pieces: Vec<&str> = edit.old.split(BREAK).collect();
    let [first, middle @ .., last] = pieces.as_slice() else {
        return Vec::new();
    };
    let shown: Vec<&DocxBlock> = document
        .blocks()
        .iter()
        .filter(|block| !block.text.trim().is_empty())
        .collect();
    let mut places = Vec::new();
    let mut from = 0;
    while let Some(window) = shown.get(from..from + pieces.len()) {
        from += 1;
        let Some(before) = window[0].text.strip_suffix(first) else {
            continue;
        };
        let Some(rest) = window[pieces.len() - 1].text.strip_prefix(last) else {
            continue;
        };
        let same = window[1..pieces.len() - 1]
            .iter()
            .zip(middle)
            .all(|(block, piece)| block.text == **piece);
        if same {
            places.push(Place {
                blocks: window.to_vec(),
                after: paragraphs(&format!("{before}{}{rest}", edit.new)),
            });
            from += pieces.len() - 1;
        }
    }
    places
}

impl Place<'_> {
    /// Leaves equal paragraphs at both ends alone and pairs the others in order.
    fn patches(self, output: &mut Vec<DocxPatch>) {
        let Self { blocks, after } = self;
        let same = |(block, text): &(&&DocxBlock, &String)| block.text == **text;
        let head = blocks.iter().zip(&after).take_while(same).count();
        let tail = if head == 0 {
            0
        } else {
            let left = blocks[head..].iter().rev();
            left.zip(after[head..].iter().rev())
                .take_while(same)
                .count()
        };
        let old = &blocks[head..blocks.len() - tail];
        let new = &after[head..after.len() - tail];
        let paired = old.len().min(new.len());
        for (block, text) in old.iter().zip(new) {
            output.push(DocxPatch::ReplaceText {
                block: block.id.clone(),
                expected: block.text.clone(),
                text: text.clone(),
            });
        }
        for block in &old[paired..] {
            output.push(DocxPatch::DeleteParagraph {
                block: block.id.clone(),
                expected: block.text.clone(),
            });
        }
        let anchor = (head + paired).checked_sub(1).map(|index| blocks[index]);
        for (text, block) in new[paired..].iter().zip(std::iter::repeat(anchor)) {
            output.extend(block.map(|block| DocxPatch::InsertAfter {
                block: block.id.clone(),
                expected: block.text.clone(),
                text: text.clone(),
            }));
        }
    }
}

/// The changes that an edit asks for.
///
/// `old_string` may cover several paragraphs, and an empty line in `new_string` starts a new one.
pub(super) fn patches(
    document: &DocxDocument,
    edit: TextEdit<'_>,
) -> Result<Vec<DocxPatch>, String> {
    if edit.old.is_empty() {
        return Err("old_string must hold the text to replace".into());
    }
    let (mut found, mut places) = inside_paragraphs(document, edit);
    if found == 0 {
        places = across_paragraphs(document, edit);
        found = places.len();
    }
    match found {
        0 => Err("old_string was not found in the document. Copy the exact text of one paragraph, or of paragraphs that follow each other with an empty line between them".into()),
        2.. if !edit.all => Err(format!(
            "old_string was found {found} times. Use a longer text or replace_all=true"
        )),
        _ => {
            let mut output = Vec::new();
            for place in places {
                place.patches(&mut output);
            }
            Ok(output)
        }
    }
}
