use super::element::{html_text, Element};
use super::latex::{is_math_environment, read};
use super::meaning::{attach, Piece};
use super::{mathml, to_latex, Math, MathFormat, MathPlace};

/// The kind of text that formulas are taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    Tex,
    Markdown,
    Html,
}

/// Longest formula between single dollar signs.
const MAX_INLINE_BYTES: usize = 2_000;

/// Finds the formulas of a text in order, with the meanings that the text gives their symbols.
///
/// Reads `$…$`, `$$…$$`, `\(…\)`, `\[…\]` and math environments in LaTeX and Markdown, `math`
/// code blocks in Markdown and `<math>` in Markdown and HTML. Comments and code are left out.
/// The source of each formula is exactly the text at its place.
pub fn extract_math(text: &str, markup: Markup) -> Vec<Math> {
    let mut scan = Scan {
        text,
        markup,
        at: 0,
        plain_from: 0,
        formulas: Vec::new(),
        pieces: Vec::new(),
        missing: Vec::new(),
    };
    scan.run();
    let mut formulas = scan.formulas;
    attach(&scan.pieces, &mut formulas);
    formulas
}

struct Scan<'a> {
    text: &'a str,
    markup: Markup,
    at: usize,
    /// Where the text that was not yet handed on begins.
    plain_from: usize,
    formulas: Vec<Math>,
    pieces: Vec<Piece>,
    /// End marks that do not occur in the rest of the text.
    missing: Vec<String>,
}

impl<'a> Scan<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn run(&mut self) {
        if self.markup == Markup::Tex {
            if let Some(start) = self.text.find("\\begin{document}") {
                self.skip_to(start);
            }
        }
        while let Some(ch) = self.rest().chars().next() {
            let used = match ch {
                '<' if self.markup != Markup::Tex => self.tag(),
                _ if self.markup == Markup::Html => false,
                '\\' => self.command(),
                '$' => self.dollars(),
                '%' if self.markup == Markup::Tex => {
                    let end = self.rest().find('\n').unwrap_or(self.rest().len());
                    self.skip_to(self.at + end);
                    true
                }
                '`' | '~' if self.markup == Markup::Markdown => self.code(ch),
                _ => false,
            };
            if !used {
                self.at += ch.len_utf8();
            }
        }
        self.plain(self.text.len());
    }

    /// Hands on the text up to `end`.
    fn plain(&mut self, end: usize) {
        let text = &self.text[self.plain_from..end];
        if !text.is_empty() {
            self.pieces.push(Piece::Text(match self.markup {
                Markup::Html => html_text(text),
                _ => text.to_string(),
            }));
        }
        self.plain_from = end;
    }

    /// Leaves out the text up to `end`.
    fn skip_to(&mut self, end: usize) {
        self.plain(self.at);
        self.at = end;
        self.plain_from = end;
    }

    /// The position of an end mark at or after `from`.
    fn find(&mut self, from: usize, mark: &str) -> Option<usize> {
        if self.missing.iter().any(|known| known == mark) {
            return None;
        }
        let found = self.text[from..].find(mark).map(|at| from + at);
        if found.is_none() {
            self.missing.push(mark.to_string());
        }
        found
    }

    fn latex(&mut self, body: (usize, usize), end: usize, display: bool) {
        let (tree, notes, label) = read(&self.text[body.0..body.1]);
        let place = MathPlace {
            range: (self.at, end),
            ..MathPlace::default()
        };
        self.add(Math {
            format: MathFormat::Latex,
            display,
            source: self.text[self.at..end].to_string(),
            latex: to_latex(&tree),
            tree,
            label,
            place,
            meanings: Vec::new(),
            notes,
        });
    }

    fn add(&mut self, math: Math) {
        self.plain(self.at);
        self.at = math.place.range.1;
        self.plain_from = self.at;
        self.pieces.push(Piece::Formula(self.formulas.len()));
        self.formulas.push(math);
    }

    fn command(&mut self) -> bool {
        let start = self.at;
        let rest = self.rest();
        for (open, close, display) in [("\\(", "\\)", false), ("\\[", "\\]", true)] {
            if rest.starts_with(open) {
                if let Some(end) = self.find(start + 2, close) {
                    self.latex((start + 2, end), end + 2, display);
                    return true;
                }
                return false;
            }
        }
        if let Some(name) = rest
            .strip_prefix("\\begin{")
            .and_then(|rest| rest.split_once('}'))
            .map(|(name, _)| name)
            .filter(|name| name.len() < 40)
        {
            let code = ["verbatim", "verbatim*", "lstlisting", "minted", "comment"].contains(&name);
            if !code && !is_math_environment(name) {
                return false;
            }
            let mark = format!("\\end{{{name}}}");
            let Some(end) = self.find(start, &mark).map(|at| at + mark.len()) else {
                return false;
            };
            if code {
                self.skip_to(end);
            } else {
                self.latex((start, end), end, name != "math");
            }
            return true;
        }
        if self.markup == Markup::Tex && rest.starts_with("\\verb") {
            let mark = rest["\\verb".len()..]
                .trim_start_matches('*')
                .chars()
                .next();
            if let Some(mark) = mark.filter(|ch| !ch.is_alphanumeric() && !ch.is_whitespace()) {
                let line = rest.find('\n').unwrap_or(rest.len());
                let body = rest.find(mark).unwrap_or(line) + mark.len_utf8();
                if let Some(end) = rest.get(body..line).and_then(|rest| rest.find(mark)) {
                    self.skip_to(start + body + end + mark.len_utf8());
                    return true;
                }
            }
        }
        // WHY: the character after a backslash is escaped and must not open a formula.
        let next = rest[1..].chars().next().map_or(0, char::len_utf8);
        self.at += 1 + next;
        true
    }

    fn dollars(&mut self) -> bool {
        let start = self.at;
        let rest = self.rest();
        if rest.starts_with("$$") {
            if let Some(end) = self.find(start + 2, "$$") {
                if !self.text[start + 2..end].trim().is_empty() {
                    self.latex((start + 2, end), end + 2, true);
                    return true;
                }
            }
            self.at += 2;
            return true;
        }
        let markdown = self.markup == Markup::Markdown;
        if markdown && rest[1..].starts_with('`') {
            let line = rest.find("\n\n").unwrap_or(rest.len());
            if let Some(end) = rest[2..line.max(2)].find("`$") {
                let end = start + 2 + end;
                self.latex((start + 2, end), end + 2, false);
                return true;
            }
        }
        let body = &rest[1..];
        if markdown && body.starts_with(char::is_whitespace) {
            return false;
        }
        let Some(end) = closing_dollar(body) else {
            return false;
        };
        let after = body[end + 1..].chars().next();
        if markdown
            && (body[..end].ends_with(char::is_whitespace)
                || after.is_some_and(|ch| ch.is_ascii_digit()))
        {
            return false;
        }
        self.latex((start + 1, start + 1 + end), start + end + 2, false);
        true
    }

    fn code(&mut self, mark: char) -> bool {
        let start = self.at;
        let rest = self.rest();
        let length = rest.len() - rest.trim_start_matches(mark).len();
        let fence = &rest[..length];
        let line_start = self.text[..start].rfind('\n').map_or(0, |at| at + 1);
        let indent = &self.text[line_start..start];
        if length >= 3 && indent.trim_start_matches([' ', '>', '\t']).is_empty() {
            let Some(line) = rest.find('\n') else {
                self.skip_to(self.text.len());
                return true;
            };
            let kind = rest[length..line].trim();
            let mut at = line + 1;
            let mut end = (rest.len(), rest.len());
            for text in rest[line + 1..].split_inclusive('\n') {
                let content = text.trim_start_matches([' ', '>', '\t']);
                if content.starts_with(fence)
                    && content.trim_matches([mark, ' ', '\r', '\n']).is_empty()
                {
                    end = (at, at + text.trim_end_matches(['\r', '\n']).len());
                    break;
                }
                at += text.len();
            }
            if kind == "math" {
                self.latex((start + line + 1, start + end.0), start + end.1, true);
            } else {
                self.skip_to(start + end.1);
            }
            return true;
        }
        if mark == '`' {
            let paragraph = rest.find("\n\n").unwrap_or(rest.len());
            let mut at = length;
            while let Some(found) = rest[at..paragraph.max(at)].find('`') {
                let from = at + found;
                let run = rest[from..].len() - rest[from..].trim_start_matches('`').len();
                if run == length {
                    self.skip_to(start + from + run);
                    return true;
                }
                at = from + run;
            }
        }
        self.at += length;
        true
    }

    fn tag(&mut self) -> bool {
        let start = self.at;
        let rest = self.rest();
        if rest.starts_with("<!--") {
            let end = self.find(start, "-->").map_or(self.text.len(), |at| at + 3);
            self.skip_to(end);
            return true;
        }
        let name: &str = rest[1..]
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != ':')
            .next()
            .unwrap_or_default();
        let skipped = ["script", "style", "template", "textarea", "code", "pre"]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known));
        let is_math = name
            .rsplit(':')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("math"));
        if !skipped && !is_math {
            return false;
        }
        let Some(end) = self.end_tag(start, name) else {
            return false;
        };
        if skipped {
            self.skip_to(end);
            return true;
        }
        let source = &self.text[start..end];
        let place = MathPlace {
            range: (start, end),
            ..MathPlace::default()
        };
        let math = match Element::from_html(source) {
            Some(element) => {
                let (tree, notes) = mathml::read(&element);
                Math {
                    format: MathFormat::MathMl,
                    display: element.attribute("display") == Some("block"),
                    source: source.to_string(),
                    latex: to_latex(&tree),
                    tree,
                    label: element.attribute("id").map(str::to_string),
                    place,
                    meanings: Vec::new(),
                    notes,
                }
            }
            None => Math::unreadable(MathFormat::MathMl, source, place),
        };
        self.add(math);
        true
    }

    /// The end of the tag that closes `name`, whatever its case.
    fn end_tag(&mut self, from: usize, name: &str) -> Option<usize> {
        let missing = format!("</{}", name.to_ascii_lowercase());
        if self.missing.contains(&missing) {
            return None;
        }
        let mut at = from;
        while let Some(found) = self.text[at..].find("</") {
            let after = at + found + 2;
            let rest = &self.text[after..];
            if rest
                .get(..name.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(name))
            {
                if let Some(end) = rest[name.len()..].find('>') {
                    if rest[name.len()..name.len() + end].trim().is_empty() {
                        return Some(after + name.len() + end + 1);
                    }
                }
            }
            at = after;
        }
        self.missing.push(missing);
        None
    }
}

/// The dollar sign that ends an inline formula, outside of braces and before an empty line.
fn closing_dollar(body: &str) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut depth = 0usize;
    let mut at = 0;
    while at < bytes.len().min(MAX_INLINE_BYTES) {
        match bytes[at] {
            b'\\' => at += 1,
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'$' if depth == 0 => return (at > 0).then_some(at),
            b'\n' => {
                let next = body[at + 1..].lines().next().unwrap_or_default();
                if next.trim().is_empty() {
                    return None;
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}
