use super::symbols::{character, command, is_word_letter, takes_body};
use super::{boxed, note, row, styled, MathNote, Node, MAX_DEPTH};

/// Reads the body of a LaTeX formula, without its delimiters.
///
/// Unknown commands stay in the tree as [`Node::Raw`] and are named in the notes. A formula whose
/// braces or environments do not close becomes a single raw node.
pub fn parse_latex(source: &str) -> (Node, Vec<MathNote>) {
    let (node, notes, _) = read(source);
    (node, notes)
}

/// Also gives the label that the formula sets for itself.
pub(super) fn read(source: &str) -> (Node, Vec<MathNote>, Option<String>) {
    let mut parser = Parser {
        source,
        at: 0,
        depth: 0,
        notes: Vec::new(),
        label: None,
    };
    match parser.items(End::Source) {
        Ok(items) => (row(items), parser.notes, parser.label),
        Err(Broken) => (
            Node::Raw(source.trim().to_string()),
            vec![MathNote::Unreadable],
            None,
        ),
    }
}

struct Broken;

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Source,
    Brace,
    Bracket,
    Right,
    /// A cell of an environment, which `&`, `\\` or `\end` closes.
    Cell,
}

struct Parser<'a> {
    source: &'a str,
    at: usize,
    depth: usize,
    notes: Vec<MathNote>,
    label: Option<String>,
}

const MATRICES: &[&str] = &[
    "matrix",
    "pmatrix",
    "bmatrix",
    "Bmatrix",
    "vmatrix",
    "Vmatrix",
    "smallmatrix",
    "cases",
    "rcases",
    "array",
    "aligned",
    "alignedat",
    "gathered",
    "split",
    "align",
    "align*",
    "alignat",
    "alignat*",
    "flalign",
    "flalign*",
    "gather",
    "gather*",
    "multline",
    "multline*",
    "eqnarray",
    "eqnarray*",
];

/// Environments that only mark their content as a formula.
const WRAPPERS: &[&str] = &["equation", "equation*", "displaymath", "math"];

pub(super) fn is_math_environment(name: &str) -> bool {
    WRAPPERS.contains(&name) || MATRICES[MATRICES.len() - 12..].contains(&name)
}

fn is_layout(name: &str) -> bool {
    matches!(
        name,
        "displaystyle"
            | "textstyle"
            | "scriptstyle"
            | "scriptscriptstyle"
            | "quad"
            | "qquad"
            | "nonumber"
            | "notag"
            | "hfill"
            | "hline"
            | "allowbreak"
            | "nobreak"
            | "thinspace"
            | "medspace"
            | "thickspace"
            | "enspace"
    )
}

fn sizes_bracket(name: &str) -> bool {
    let name = name.strip_suffix(['l', 'r', 'm']).unwrap_or(name);
    matches!(name, "big" | "Big" | "bigg" | "Bigg" | "middle")
}

fn text_command(name: &str) -> bool {
    matches!(
        name,
        "text"
            | "textrm"
            | "textnormal"
            | "textbf"
            | "textit"
            | "textsf"
            | "texttt"
            | "mbox"
            | "hbox"
    )
}

fn switches_font(name: &str) -> Option<&'static str> {
    Some(match name {
        "bf" => "mathbf",
        "rm" => "mathrm",
        "it" => "mathit",
        "cal" => "mathcal",
        "sf" => "mathsf",
        "tt" => "mathtt",
        _ => return None,
    })
}

/// Undoes the escapes that text inside a formula needs.
fn plain_text(source: &str) -> String {
    let mut output = String::new();
    let mut rest = source;
    while let Some(ch) = rest.chars().next() {
        if ch == '\\' {
            if let Some(next) = rest[1..]
                .chars()
                .next()
                .filter(|ch| "$%&#_{} ".contains(*ch))
            {
                output.push(next);
                rest = &rest[2..];
                continue;
            }
            let named = [
                ("\\textbackslash{}", '\\'),
                ("\\textasciicircum{}", '^'),
                ("\\textasciitilde{}", '~'),
            ];
            if let Some((name, ch)) = named.iter().find(|(name, _)| rest.starts_with(name)) {
                output.push(*ch);
                rest = &rest[name.len()..];
                continue;
            }
        }
        output.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    output
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn take(&mut self, text: &str) -> bool {
        let found = self.rest().starts_with(text);
        if found {
            self.at += text.len();
        }
        found
    }

    fn skip_blank(&mut self) {
        while let Some(ch) = self.peek() {
            if ch == '%' {
                let line = self.rest().find('\n').unwrap_or(self.rest().len());
                self.at += line;
            } else if ch.is_whitespace() {
                self.at += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    /// The name of the command that starts here, without its backslash.
    fn command_name(&self) -> Option<&'a str> {
        let rest = self.rest().strip_prefix('\\')?;
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let length = if letters > 0 {
            letters
        } else {
            rest.chars().next().map_or(0, char::len_utf8)
        };
        Some(&rest[..length])
    }

    fn take_command(&mut self) -> &'a str {
        let name = self.command_name().unwrap_or_default();
        self.at += 1 + name.len();
        name
    }

    fn deeper<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Broken>,
    ) -> Result<T, Broken> {
        if self.depth == MAX_DEPTH {
            return Err(Broken);
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        result
    }

    /// Reads up to an end mark. All but the marks of a cell are consumed.
    fn items(&mut self, end: End) -> Result<Vec<Node>, Broken> {
        let mut items: Vec<Node> = Vec::new();
        loop {
            self.skip_blank();
            let Some(ch) = self.peek() else {
                return if end == End::Source {
                    Ok(items)
                } else {
                    Err(Broken)
                };
            };
            let name = self.command_name();
            match (ch, name) {
                ('}', _) if end == End::Brace => {
                    self.at += 1;
                    return Ok(items);
                }
                (']', _) if end == End::Bracket => {
                    self.at += 1;
                    return Ok(items);
                }
                ('}', _) => return Err(Broken),
                (_, Some("right")) if end == End::Right => {
                    self.take_command();
                    return Ok(items);
                }
                ('&', _) if end == End::Cell => return Ok(items),
                (_, Some("\\" | "end" | "cr" | "tabularnewline")) if end == End::Cell => {
                    return Ok(items);
                }
                (_, Some("right" | "end")) => return Err(Broken),
                (_, Some(kind @ ("over" | "atop" | "choose"))) => {
                    self.take_command();
                    let under = self.items(end)?;
                    let kind = match kind {
                        "over" => "frac",
                        "choose" => "binom",
                        other => other,
                    };
                    return Ok(vec![Node::Fraction {
                        kind: kind.into(),
                        over: boxed(items),
                        under: boxed(under),
                    }]);
                }
                (_, Some(name)) if switches_font(name).is_some() => {
                    self.take_command();
                    let body = self.items(end)?;
                    if let Some(font) = switches_font(name).filter(|_| !body.is_empty()) {
                        items.push(styled(font, row(body)));
                    }
                    return Ok(items);
                }
                _ => {}
            }
            let after_raw = matches!(items.last(), Some(Node::Raw(raw)) if raw
                .strip_prefix('\\')
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_alphabetic())));
            if let Some(atom) = self.atom(after_raw)? {
                let node = self.scripts(atom)?;
                items.push(node);
            }
        }
    }

    fn scripts(&mut self, base: Node) -> Result<Node, Broken> {
        let mut limits = matches!(&base, Node::Function(name) if name.ends_with('*'));
        let (mut sub, mut sup) = (None::<Vec<Node>>, None::<Vec<Node>>);
        loop {
            let start = self.at;
            self.skip_blank();
            if self.command_name() == Some("limits") {
                self.take_command();
                limits = true;
            } else if self.command_name() == Some("nolimits") {
                self.take_command();
                limits = false;
            } else if self.take("'") {
                sup.get_or_insert_default().push(Node::Operator("′".into()));
            } else if self.peek() == Some('^')
                && sup.as_ref().is_none_or(|parts| {
                    parts.iter().all(|part| *part == Node::Operator("′".into()))
                })
            {
                self.at += 1;
                let part = self.argument()?;
                let parts = sup.get_or_insert_default();
                match part {
                    Node::Row(inner) if !parts.is_empty() => parts.extend(inner),
                    other => parts.push(other),
                }
            } else if self.peek() == Some('_') && sub.is_none() {
                self.at += 1;
                sub = Some(vec![self.argument()?]);
            } else {
                if sub.is_none() && sup.is_none() {
                    self.at = start;
                    return Ok(base);
                }
                break;
            }
        }
        let (sub, sup) = (sub.map(boxed), sup.map(boxed));
        let base = Box::new(base);
        let node = if limits {
            Node::Limits {
                base,
                under: sub,
                over: sup,
            }
        } else {
            Node::Script { base, sub, sup }
        };
        self.skip_blank();
        if matches!(self.peek(), Some('^' | '_')) {
            return self.deeper(|parser| parser.scripts(node));
        }
        Ok(node)
    }

    /// One argument: a group in braces or the next single character or command.
    fn argument(&mut self) -> Result<Node, Broken> {
        self.skip_blank();
        if self.take("{") {
            return self.deeper(|parser| Ok(row(parser.items(End::Brace)?)));
        }
        match self.peek() {
            None | Some('}' | '&' | '^' | '_') => Err(Broken),
            Some('\\') => {
                let node = self.deeper(|parser| parser.atom(false))?;
                Ok(node.unwrap_or(Node::Row(Vec::new())))
            }
            Some(ch) => {
                self.at += ch.len_utf8();
                Ok(character(ch).unwrap_or(Node::Row(Vec::new())))
            }
        }
    }

    /// The text of a braced argument as written.
    fn raw_argument(&mut self) -> Result<&'a str, Broken> {
        self.skip_blank();
        if !self.take("{") {
            return Err(Broken);
        }
        let start = self.at;
        let mut open = 1usize;
        while let Some(ch) = self.peek() {
            match ch {
                '\\' => self.at += self.command_name().map_or(0, str::len),
                '{' => open += 1,
                '}' => open -= 1,
                _ => {}
            }
            if open == 0 {
                self.at += 1;
                return Ok(&self.source[start..self.at - 1]);
            }
            self.at += ch.len_utf8();
        }
        Err(Broken)
    }

    fn option(&mut self) -> Result<Option<Node>, Broken> {
        self.skip_blank();
        if !self.take("[") {
            return Ok(None);
        }
        self.deeper(|parser| Ok(Some(row(parser.items(End::Bracket)?))))
    }

    /// A bracket after `\left` or `\big`. A dot is an invisible one.
    fn bracket(&mut self) -> Result<String, Broken> {
        self.skip_blank();
        if self.peek() == Some('\\') {
            let name = self.take_command();
            return match command(name) {
                Some(Node::Operator(text)) => Ok(text),
                _ => Err(Broken),
            };
        }
        let ch = self.peek().ok_or(Broken)?;
        self.at += ch.len_utf8();
        Ok(match ch {
            '.' => String::new(),
            '<' => "⟨".into(),
            '>' => "⟩".into(),
            _ => ch.to_string(),
        })
    }

    fn atom(&mut self, after_raw: bool) -> Result<Option<Node>, Broken> {
        let Some(ch) = self.peek() else {
            return Ok(None);
        };
        match ch {
            '{' => {
                self.at += 1;
                let items = self.deeper(|parser| parser.items(End::Brace))?;
                Ok(Some(if after_raw {
                    Node::Row(items)
                } else {
                    row(items)
                }))
            }
            '\\' => self.command(),
            '~' => {
                self.at += 1;
                Ok(Some(Node::Space("~".into())))
            }
            '^' | '_' => Ok(Some(Node::Row(Vec::new()))),
            '\'' => Ok(Some(Node::Row(Vec::new()))),
            '&' => {
                self.at += 1;
                Ok(Some(Node::Raw("&".into())))
            }
            '0'..='9' => {
                let rest = self.rest().as_bytes();
                let digit = |at: usize| rest.get(at).is_some_and(u8::is_ascii_digit);
                let mut length = 0;
                while digit(length) || (rest.get(length) == Some(&b'.') && digit(length + 1)) {
                    length += 1;
                }
                let text = self.rest()[..length].to_string();
                self.at += length;
                Ok(Some(Node::Number(text)))
            }
            _ if is_word_letter(ch) => {
                let word: String = self
                    .rest()
                    .chars()
                    .take_while(|ch| is_word_letter(*ch))
                    .collect();
                self.at += word.len();
                Ok(Some(Node::Identifier(word)))
            }
            _ => {
                self.at += ch.len_utf8();
                Ok(character(ch))
            }
        }
    }

    fn command(&mut self) -> Result<Option<Node>, Broken> {
        let name = self.take_command();
        Ok(Some(match name {
            "" => return Err(Broken),
            "," | ";" | ":" | "!" | " " | "\\" | ">" | "/" | "-" => {
                Node::Space(format!("\\{name}"))
            }
            "frac" | "dfrac" | "tfrac" | "cfrac" | "binom" | "dbinom" | "tbinom" => {
                Node::Fraction {
                    kind: name.into(),
                    over: Box::new(self.argument()?),
                    under: Box::new(self.argument()?),
                }
            }
            "sqrt" => Node::Root {
                index: self.option()?.map(Box::new),
                body: Box::new(self.argument()?),
            },
            "left" => {
                let open = self.bracket()?;
                let body = self.deeper(|parser| parser.items(End::Right))?;
                Node::Fenced {
                    open,
                    close: self.bracket()?,
                    body: boxed(body),
                }
            }
            "begin" => return self.environment().map(Some),
            "overset" | "stackrel" => {
                let over = Some(Box::new(self.argument()?));
                match self.argument()? {
                    Node::Limits {
                        base,
                        under,
                        over: None,
                    } => Node::Limits { base, under, over },
                    base => Node::Limits {
                        base: Box::new(base),
                        under: None,
                        over,
                    },
                }
            }
            "underset" => {
                let under = self.argument()?;
                Node::Limits {
                    base: Box::new(self.argument()?),
                    under: Some(Box::new(under)),
                    over: None,
                }
            }
            "xrightarrow" | "xleftarrow" => {
                let under = self.option()?.map(Box::new);
                let over = Some(Box::new(self.argument()?));
                let arrow = if name == "xrightarrow" { "→" } else { "←" };
                Node::Limits {
                    base: Box::new(Node::Operator(arrow.into())),
                    under,
                    over,
                }
            }
            "operatorname" => {
                let star = if self.take("*") { "*" } else { "" };
                let name = self.raw_argument()?.trim();
                Node::Function(format!("{name}{star}"))
            }
            "bmod" | "mod" => Node::Function("mod".into()),
            "label" => {
                self.label = Some(self.raw_argument()?.to_string());
                return Ok(None);
            }
            "tag" => {
                self.take("*");
                let text = self.raw_argument()?;
                Node::Raw(format!("\\tag{{{text}}}"))
            }
            "not" => match self.argument()? {
                Node::Operator(text) if text == "=" => Node::Operator("≠".into()),
                Node::Operator(text) if text == "∈" => Node::Operator("∉".into()),
                other => styled("not", other),
            },
            "mathrm" => match self.argument()? {
                body @ Node::Row(_) => match word(&body) {
                    Some(word) => Node::Identifier(word),
                    None => styled(name, body),
                },
                body => styled(name, body),
            },
            _ if text_command(name) => {
                let text = Node::Text(plain_text(self.raw_argument()?));
                match name {
                    "textbf" | "textit" | "textsf" | "texttt" => styled(name, text),
                    _ => text,
                }
            }
            _ if is_layout(name) => Node::Space(format!("\\{name}")),
            _ if sizes_bracket(name) => {
                let bracket = self.bracket()?;
                let written = super::write::bracket(&bracket);
                Node::Raw(format!("\\{name}{written}"))
            }
            _ if takes_body(name) => styled(name, self.argument()?),
            _ => match command(name) {
                Some(node) => node,
                None => {
                    note(
                        &mut self.notes,
                        MathNote::UnknownCommand { name: name.into() },
                    );
                    Node::Raw(format!("\\{name}"))
                }
            },
        }))
    }

    fn environment(&mut self) -> Result<Node, Broken> {
        let start = self.at - "\\begin".len();
        let name = self.raw_argument()?;
        if WRAPPERS.contains(&name) {
            let mut rows = self.rows(name)?;
            return match (rows.pop(), rows.is_empty()) {
                (Some(mut cells), true) if cells.len() == 1 => Ok(cells.remove(0)),
                _ => Err(Broken),
            };
        }
        if !MATRICES.contains(&name) {
            let end = format!("\\end{{{name}}}");
            let length = self.rest().find(&end).ok_or(Broken)?;
            self.at += length + end.len();
            note(
                &mut self.notes,
                MathNote::UnknownCommand { name: name.into() },
            );
            return Ok(Node::Raw(self.source[start..self.at].to_string()));
        }
        let columns = if name == "array" || name.starts_with("alignat") || name == "alignedat" {
            if self.rest().starts_with('[') {
                self.option()?;
            }
            Some(self.raw_argument()?.to_string())
        } else {
            None
        };
        Ok(Node::Matrix {
            kind: name.into(),
            columns,
            rows: self.rows(name)?,
        })
    }

    fn rows(&mut self, name: &str) -> Result<Vec<Vec<Node>>, Broken> {
        let mut rows = vec![Vec::new()];
        loop {
            let cell = self.deeper(|parser| parser.items(End::Cell))?;
            let is_empty = cell.is_empty();
            if let Some(cells) = rows.last_mut() {
                cells.push(row(cell));
            }
            if self.take("&") {
                continue;
            }
            if self.take_command() == "end" {
                if self.raw_argument()? != name {
                    return Err(Broken);
                }
                if is_empty && rows.len() > 1 && rows.last().is_some_and(|cells| cells.len() == 1) {
                    rows.pop();
                }
                return Ok(rows);
            }
            self.take("*");
            if self.rest().starts_with('[') {
                let close = self.rest().find(']').ok_or(Broken)?;
                self.at += close + 1;
            }
            rows.push(Vec::new());
        }
    }
}

/// The word that a row of single letters spells.
fn word(node: &Node) -> Option<String> {
    let Node::Row(parts) = node else {
        return None;
    };
    parts
        .iter()
        .map(|part| match part {
            Node::Identifier(text) if text.is_ascii() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Option<String>>()
        .filter(|word| word.len() > 1)
}
