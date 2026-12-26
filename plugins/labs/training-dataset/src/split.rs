//! Cuts a text into samples.

/// Paragraphs, joined while they fit into `longest` characters and cut between words when one alone
/// is longer.
pub fn pieces(text: &str, longest: usize) -> Vec<String> {
    let longest = longest.max(1);
    let mut found: Vec<String> = Vec::new();
    let mut now = String::new();
    let mut length = 0;
    let paragraphs = text.split("\n\n").map(str::trim);
    for paragraph in paragraphs.filter(|text| !text.is_empty()) {
        for part in cut(paragraph, longest) {
            let more = part.chars().count();
            if length > 0 && length + 2 + more > longest {
                found.push(std::mem::take(&mut now));
                length = 0;
            }
            if length > 0 {
                now.push_str("\n\n");
                length += 2;
            }
            now.push_str(part);
            length += more;
        }
    }
    if length > 0 {
        found.push(now);
    }
    found
}

fn cut(mut text: &str, longest: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    while let Some((limit, _)) = text.char_indices().nth(longest) {
        let head = &text[..limit];
        let ends_here = text[limit..].starts_with(char::is_whitespace);
        let end = head
            .rfind(char::is_whitespace)
            .filter(|end| *end > 0 && !ends_here)
            .unwrap_or(limit);
        parts.push(text[..end].trim_end());
        text = text[end..].trim_start();
    }
    if !text.is_empty() {
        parts.push(text);
    }
    parts
}
