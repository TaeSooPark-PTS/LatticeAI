use super::lexer::{error_literal, tokens, Kind, Token};
use super::{Axis, Corner, Dialect, Expr, Op, Reference, MAX_COLS, MAX_ROWS};

const MAX_LENGTH: usize = 65_536;
const MAX_DEPTH: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FormulaError {
    #[error("the formula cannot be read")]
    Syntax,
    #[error("the formula is too long or nested too deeply")]
    Limit,
}

/// Reads one formula, with or without its leading `=` and dialect prefix.
pub fn parse(source: &str, dialect: Dialect) -> Result<Expr, FormulaError> {
    if source.len() > MAX_LENGTH {
        return Err(FormulaError::Limit);
    }
    let mut dialect = dialect;
    let mut body = source.trim();
    for (prefix, written_as) in [
        ("of:", Dialect::OpenFormula),
        ("oooc:", Dialect::OpenFormula),
        ("msoxl:", Dialect::Excel),
    ] {
        if let Some(rest) = body
            .strip_prefix(prefix)
            .filter(|rest| rest.starts_with('='))
        {
            body = rest;
            dialect = written_as;
        }
    }
    let body = body.strip_prefix('=').unwrap_or(body);
    let mut parser = Parser {
        tokens: tokens(body, dialect)?,
        at: 0,
        depth: 0,
        dialect,
    };
    let expr = parser.level(0)?;
    if parser.at == parser.tokens.len() {
        Ok(expr)
    } else {
        Err(FormulaError::Syntax)
    }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    dialect: Dialect,
}

const LEVELS: [&[(&str, Op)]; 5] = [
    &[
        ("=", Op::Equal),
        ("<>", Op::NotEqual),
        ("<=", Op::LessEqual),
        (">=", Op::GreaterEqual),
        ("<", Op::Less),
        (">", Op::Greater),
    ],
    &[("&", Op::Concat)],
    &[("+", Op::Add), ("-", Op::Subtract)],
    &[("*", Op::Multiply), ("/", Op::Divide)],
    &[("^", Op::Power)],
];

fn axis(text: &str, limit: u32, column: bool) -> Option<Axis> {
    let digits = text.strip_prefix('$');
    let absolute = digits.is_some();
    let digits = digits.unwrap_or(text);
    let number = if column {
        if !(1..=3).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        digits.bytes().fold(0, |sum, byte| {
            sum * 26 + u32::from(byte.to_ascii_uppercase() - b'A') + 1
        })
    } else {
        if !digits.starts_with(|ch: char| ('1'..='9').contains(&ch)) {
            return None;
        }
        digits.parse().ok()?
    };
    (1..=limit).contains(&number).then(|| Axis {
        at: number - 1,
        absolute,
    })
}

/// Reads `B3`, `$B$3`, `B` or `3`.
fn corner(text: &str) -> Option<Corner> {
    let split = text
        .char_indices()
        .skip(1)
        .find(|(at, ch)| {
            (*ch == '$' || ch.is_ascii_digit()) && text[..*at].contains(|c: char| c.is_alphabetic())
        })
        .map(|(at, _)| at);
    if let Some(at) = split {
        return Some(Corner {
            col: Some(axis(&text[..at], MAX_COLS, true)?),
            row: Some(axis(&text[at..], MAX_ROWS, false)?),
        });
    }
    let (col, row) = (axis(text, MAX_COLS, true), axis(text, MAX_ROWS, false));
    (col.is_some() || row.is_some()).then_some(Corner { row, col })
}

fn is_cell(corner: &Corner) -> bool {
    corner.row.is_some() && corner.col.is_some()
}

fn same_shape(first: &Corner, last: &Corner) -> bool {
    first.row.is_some() == last.row.is_some() && first.col.is_some() == last.col.is_some()
}

fn is_reference(expr: &Expr) -> bool {
    match expr {
        Expr::Reference(_) | Expr::Name { .. } | Expr::Table { .. } | Expr::Union(_) => true,
        Expr::Call { name, .. } => matches!(
            name.as_str(),
            "INDEX" | "OFFSET" | "INDIRECT" | "CHOOSE" | "IF" | "XLOOKUP"
        ),
        Expr::Chain { rest, .. } => rest
            .iter()
            .all(|(op, _)| matches!(op, Op::Range | Op::Intersect)),
        Expr::Error(name) => name == "#REF!",
        _ => false,
    }
}

/// Splits `[Book.xlsx]Sheet` and `First:Last` as a quoted sheet name may hold them.
fn sheet_parts(text: &str) -> (Option<String>, Option<String>, Option<String>) {
    let (book, sheet) = match text.rsplit_once(']') {
        Some((book, sheet)) => (Some(book.replace('[', "")), sheet),
        None => (None, text),
    };
    let (first, last) = match sheet.split_once(':') {
        Some((first, last)) => (first, Some(last.to_string())),
        None => (sheet, None),
    };
    (book, Some(first.to_string()), last)
}

impl Parser {
    fn peek(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead)
    }

    fn symbol_at(&self, ahead: usize, text: &str) -> bool {
        self.peek(ahead)
            .is_some_and(|token| token.kind == Kind::Symbol && token.text == text)
    }

    fn take_symbol(&mut self, text: &str) -> bool {
        let found = self.symbol_at(0, text);
        self.at += usize::from(found);
        found
    }

    fn separator(&self) -> &'static str {
        match self.dialect {
            Dialect::Excel => ",",
            Dialect::OpenFormula => ";",
        }
    }

    fn level(&mut self, level: usize) -> Result<Expr, FormulaError> {
        let Some(operators) = LEVELS.get(level) else {
            return self.prefix();
        };
        let first = self.level(level + 1)?;
        let mut rest = Vec::new();
        while let Some((_, op)) = operators.iter().find(|(text, _)| self.symbol_at(0, text)) {
            self.at += 1;
            rest.push((*op, self.level(level + 1)?));
        }
        Ok(chain(first, rest))
    }

    fn nested<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, FormulaError>,
    ) -> Result<T, FormulaError> {
        if self.depth == MAX_DEPTH {
            return Err(FormulaError::Limit);
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        result
    }

    fn prefix(&mut self) -> Result<Expr, FormulaError> {
        if self.take_symbol("-") {
            let inner = self.nested(Self::prefix)?;
            return Ok(Expr::Negate(Box::new(inner)));
        }
        if self.take_symbol("+") || self.take_symbol("@") {
            return self.nested(Self::prefix);
        }
        let mut expr = self.reference_operators()?;
        let mut percents = 0;
        while self.take_symbol("%") {
            percents += 1;
            if percents > MAX_DEPTH {
                return Err(FormulaError::Limit);
            }
            expr = Expr::Percent(Box::new(expr));
        }
        Ok(expr)
    }

    fn reference_operators(&mut self) -> Result<Expr, FormulaError> {
        let first = self.primary()?;
        let mut rest = Vec::new();
        loop {
            while self.take_symbol("#") {}
            let left = rest.last().map_or(&first, |(_, expr)| expr);
            if !is_reference(left) {
                break;
            }
            if self.take_symbol(":") {
                rest.push((Op::Range, self.primary()?));
            } else if self.dialect == Dialect::OpenFormula && self.take_symbol("!") {
                rest.push((Op::Intersect, self.primary()?));
            } else if self.dialect == Dialect::OpenFormula && self.symbol_at(0, "~") {
                let mut parts = vec![chain(first, rest)];
                while self.take_symbol("~") {
                    parts.push(self.primary()?);
                }
                return Ok(Expr::Union(parts));
            } else if self.dialect == Dialect::Excel
                && self.peek(0).is_some_and(|token| {
                    token.space_before && matches!(token.kind, Kind::Word | Kind::Quoted)
                })
            {
                rest.push((Op::Intersect, self.primary()?));
            } else {
                break;
            }
        }
        Ok(chain(first, rest))
    }

    fn primary(&mut self) -> Result<Expr, FormulaError> {
        let token = self.peek(0).cloned().ok_or(FormulaError::Syntax)?;
        match token.kind {
            Kind::Text => {
                self.at += 1;
                Ok(Expr::Text(token.text))
            }
            Kind::Error => {
                self.at += 1;
                if token.text == "#REF!" {
                    while self.peek(0).is_some_and(|next| {
                        !next.space_before
                            && matches!(next.kind, Kind::Word)
                            && corner(&next.text).is_some()
                    }) {
                        self.at += 1;
                    }
                }
                Ok(Expr::Error(token.text))
            }
            Kind::Number if self.symbol_at(1, ":") => self.word(),
            Kind::Number => {
                self.at += 1;
                let value = token.text.parse().map_err(|_| FormulaError::Syntax)?;
                Ok(Expr::Number {
                    value,
                    text: token.text,
                })
            }
            Kind::Word | Kind::Quoted => self.word(),
            Kind::Bracket if self.dialect == Dialect::OpenFormula => {
                self.at += 1;
                open_reference(&token.text)
            }
            Kind::Bracket => self.bracket(token.text),
            Kind::Symbol if token.text == "(" => {
                self.at += 1;
                let mut parts = vec![self.nested(|parser| parser.level(0))?];
                while self.dialect == Dialect::Excel && self.take_symbol(",") {
                    parts.push(self.nested(|parser| parser.level(0))?);
                }
                if !self.take_symbol(")") {
                    return Err(FormulaError::Syntax);
                }
                match parts.pop() {
                    Some(only) if parts.is_empty() => Ok(only),
                    Some(last) => {
                        parts.push(last);
                        Ok(Expr::Union(parts))
                    }
                    None => Err(FormulaError::Syntax),
                }
            }
            Kind::Symbol if token.text == "{" => {
                self.at += 1;
                self.array()
            }
            Kind::Symbol => Err(FormulaError::Syntax),
        }
    }

    /// `[1]Sheet1!A1`, `[Book.xlsx]Sheet1!A1` or `[@Amount]` inside a table.
    fn bracket(&mut self, text: String) -> Result<Expr, FormulaError> {
        self.at += 1;
        let adjacent = self.peek(0).is_some_and(|token| {
            !token.space_before && matches!(token.kind, Kind::Word | Kind::Quoted)
        });
        if adjacent && self.symbol_at(1, "!") {
            let sheet = self.tokens[self.at].text.clone();
            self.at += 2;
            return self.on_sheet(Some(text), Some(sheet), None);
        }
        if self.take_symbol("!") {
            return self.on_sheet(Some(text), None, None);
        }
        Ok(Expr::Table {
            table: String::new(),
            selector: text,
        })
    }

    fn word(&mut self) -> Result<Expr, FormulaError> {
        let token = self.tokens[self.at].clone();
        let is_name = |token: &Token| matches!(token.kind, Kind::Word | Kind::Quoted);
        if self.symbol_at(1, "!") {
            self.at += 2;
            let (book, sheet, last) = sheet_parts(&token.text);
            return self.on_sheet(book, sheet, last);
        }
        if self.symbol_at(1, ":") && self.symbol_at(3, "!") && self.peek(2).is_some_and(is_name) {
            let last = self.tokens[self.at + 2].text.clone();
            self.at += 4;
            return self.on_sheet(None, Some(token.text), Some(last));
        }
        if token.kind == Kind::Quoted {
            return Err(FormulaError::Syntax);
        }
        if self.symbol_at(1, "(") && token.kind == Kind::Word {
            self.at += 2;
            return self.call(&token.text);
        }
        if let Some(selector) = self
            .peek(1)
            .filter(|next| next.kind == Kind::Bracket && !next.space_before)
        {
            let selector = selector.text.clone();
            self.at += 2;
            return Ok(Expr::Table {
                table: token.text,
                selector,
            });
        }
        self.on_sheet(None, None, None)
    }

    /// Reads what follows a sheet name, or a plain cell, area or name.
    fn on_sheet(
        &mut self,
        book: Option<String>,
        sheet: Option<String>,
        last_sheet: Option<String>,
    ) -> Result<Expr, FormulaError> {
        let token = self.peek(0).cloned().ok_or(FormulaError::Syntax)?;
        self.at += 1;
        if token.kind == Kind::Error {
            return Ok(Expr::Error(token.text));
        }
        if !matches!(token.kind, Kind::Word | Kind::Number) {
            return Err(FormulaError::Syntax);
        }
        let first = corner(&token.text);
        if let (Some(first), true) = (first, self.symbol_at(0, ":")) {
            let last = self
                .peek(1)
                .filter(|next| matches!(next.kind, Kind::Word | Kind::Number))
                .and_then(|next| corner(&next.text))
                .filter(|last| same_shape(&first, last));
            if let Some(last) = last.filter(|_| !self.symbol_at(2, "(") && !self.symbol_at(2, "!"))
            {
                self.at += 2;
                return Ok(Expr::Reference(Reference {
                    book,
                    sheet,
                    last_sheet,
                    first,
                    last,
                }));
            }
        }
        if let Some(cell) = first.filter(is_cell) {
            return Ok(Expr::Reference(Reference {
                book,
                sheet,
                last_sheet,
                first: cell,
                last: cell,
            }));
        }
        let starts_name = |ch: char| ch.is_alphabetic() || matches!(ch, '_' | '\\');
        if token.kind != Kind::Word || !token.text.starts_with(starts_name) {
            return Err(FormulaError::Syntax);
        }
        if sheet.is_none() && book.is_none() {
            match token.text.to_ascii_uppercase().as_str() {
                "TRUE" => return Ok(Expr::Bool(true)),
                "FALSE" => return Ok(Expr::Bool(false)),
                _ => {}
            }
        }
        Ok(Expr::Name {
            book,
            sheet,
            name: token.text,
        })
    }

    fn call(&mut self, name: &str) -> Result<Expr, FormulaError> {
        let mut name = name.to_uppercase();
        for prefix in [
            "_XLFN.",
            "_XLWS.",
            "_XLUDF.",
            "COM.MICROSOFT.",
            "ORG.LIBREOFFICE.",
            "ORG.OPENOFFICE.",
        ] {
            if let Some(rest) = name.strip_prefix(prefix) {
                name = rest.to_string();
            }
        }
        let separator = self.separator();
        let mut args = Vec::new();
        if self.take_symbol(")") {
            return Ok(Expr::Call { name, args });
        }
        loop {
            if self.symbol_at(0, separator) || self.symbol_at(0, ")") {
                args.push(Expr::Missing);
            } else {
                args.push(self.nested(|parser| parser.level(0))?);
            }
            if self.take_symbol(")") {
                return Ok(Expr::Call { name, args });
            }
            if !self.take_symbol(separator) {
                return Err(FormulaError::Syntax);
            }
        }
    }

    fn array(&mut self) -> Result<Expr, FormulaError> {
        let (column, line) = match self.dialect {
            Dialect::Excel => (",", ";"),
            Dialect::OpenFormula => (";", "|"),
        };
        let mut rows = vec![Vec::new()];
        loop {
            let value = self.nested(Self::prefix)?;
            if let Some(row) = rows.last_mut() {
                row.push(value);
            }
            if self.take_symbol("}") {
                return Ok(Expr::Array(rows));
            }
            if self.take_symbol(line) {
                rows.push(Vec::new());
            } else if !self.take_symbol(column) {
                return Err(FormulaError::Syntax);
            }
        }
    }
}

fn chain(first: Expr, rest: Vec<(Op, Expr)>) -> Expr {
    if rest.is_empty() {
        first
    } else {
        Expr::Chain {
            first: Box::new(first),
            rest,
        }
    }
}

struct OpenCorner {
    book: Option<String>,
    sheet: Option<String>,
    corner: Corner,
}

/// Splits at the first `separator` outside single quotes.
fn split_unquoted(text: &str, separator: char) -> (&str, Option<&str>) {
    let mut in_quotes = false;
    for (at, ch) in text.char_indices() {
        match ch {
            '\'' => in_quotes = !in_quotes,
            _ if ch == separator && !in_quotes => {
                return (&text[..at], Some(&text[at + ch.len_utf8()..]));
            }
            _ => {}
        }
    }
    (text, None)
}

fn unquoted(text: &str) -> String {
    let text = text.strip_prefix('$').unwrap_or(text);
    match text
        .strip_prefix('\'')
        .and_then(|text| text.strip_suffix('\''))
    {
        Some(inner) => inner.replace("''", "'"),
        None => text.to_string(),
    }
}

fn open_corner(text: &str) -> Option<OpenCorner> {
    let (book, place) = match split_unquoted(text, '#') {
        (book, Some(place)) => (Some(unquoted(book)), place),
        (place, None) => (None, place),
    };
    let (sheet, cell) = split_unquoted(place, '.');
    Some(OpenCorner {
        book,
        sheet: Some(unquoted(sheet)).filter(|sheet| !sheet.is_empty()),
        corner: corner(cell?)?,
    })
}

/// Reads the inside of `[Sheet1.A1:.B2]`.
fn open_reference(text: &str) -> Result<Expr, FormulaError> {
    let mut in_quotes = false;
    for (at, ch) in text.char_indices() {
        in_quotes ^= ch == '\'';
        if ch == '#' && !in_quotes {
            if let Some(error) = error_literal(&text[at..]) {
                return Ok(Expr::Error(error.to_string()));
            }
        }
    }
    let (first, last) = split_unquoted(text, ':');
    let first = open_corner(first).ok_or(FormulaError::Syntax)?;
    let last = match last {
        Some(last) => open_corner(last).ok_or(FormulaError::Syntax)?,
        None if is_cell(&first.corner) => OpenCorner {
            book: None,
            sheet: None,
            corner: first.corner,
        },
        None => return Err(FormulaError::Syntax),
    };
    if !same_shape(&first.corner, &last.corner) {
        return Err(FormulaError::Syntax);
    }
    Ok(Expr::Reference(Reference {
        book: first.book,
        last_sheet: last
            .sheet
            .filter(|sheet| Some(sheet) != first.sheet.as_ref()),
        sheet: first.sheet,
        first: first.corner,
        last: last.corner,
    }))
}
