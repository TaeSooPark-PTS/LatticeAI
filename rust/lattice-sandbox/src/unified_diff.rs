use lattice_harness_api::{HarnessError, HarnessResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<HunkLine>,
    pub old_no_eol: bool,
    pub new_no_eol: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub hunks: Vec<Hunk>,
}

impl FilePatch {
    pub fn target(&self) -> HarnessResult<&str> {
        match (&self.old_path, &self.new_path) {
            (Some(old), Some(new)) if old != new => Err(HarnessError::invalid(format!(
                "renames are not supported ({old} -> {new})"
            ))),
            (_, Some(path)) | (Some(path), None) => Ok(path),
            (None, None) => Err(HarnessError::invalid("diff names no file")),
        }
    }

    pub fn creates(&self) -> bool {
        self.old_path.is_none()
    }

    pub fn deletes(&self) -> bool {
        self.new_path.is_none()
    }
}

fn invalid(line: usize, detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::invalid(format!("unified diff line {}: {detail}", line + 1))
}

fn header_path(raw: &str, prefix: &str) -> Option<String> {
    let value = raw
        .split('\t')
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .trim();
    if value == "/dev/null" {
        return None;
    }
    let stripped = value.strip_prefix(prefix).unwrap_or(value);
    Some(stripped.to_string())
}

fn parse_range(text: &str, line: usize) -> HarnessResult<(usize, usize)> {
    let (start, len) = match text.split_once(',') {
        Some((start, len)) => (start, len),
        None => (text, "1"),
    };
    let start = start
        .parse::<usize>()
        .map_err(|_| invalid(line, format!("bad range {text:?}")))?;
    let len = len
        .parse::<usize>()
        .map_err(|_| invalid(line, format!("bad range {text:?}")))?;
    Ok((start, len))
}

fn parse_hunk_header(text: &str, line: usize) -> HarnessResult<(usize, usize, usize, usize)> {
    let body = text
        .strip_prefix("@@ -")
        .ok_or_else(|| invalid(line, "bad hunk header"))?;
    let (ranges, _) = body
        .split_once(" @@")
        .ok_or_else(|| invalid(line, "bad hunk header"))?;
    let (old, new) = ranges
        .split_once(" +")
        .ok_or_else(|| invalid(line, "bad hunk header"))?;
    let (old_start, old_len) = parse_range(old, line)?;
    let (new_start, new_len) = parse_range(new, line)?;
    Ok((old_start, old_len, new_start, new_len))
}

pub fn parse(diff: &str) -> HarnessResult<Vec<FilePatch>> {
    let lines: Vec<&str> = diff.split('\n').collect();
    let mut files: Vec<FilePatch> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if let Some(rest) = line.strip_prefix("--- ") {
            let next = lines
                .get(index + 1)
                .and_then(|l| l.strip_prefix("+++ "))
                .ok_or_else(|| invalid(index, "'---' header without '+++'"))?;
            files.push(FilePatch {
                old_path: header_path(rest, "a/"),
                new_path: header_path(next, "b/"),
                hunks: Vec::new(),
            });
            index += 2;
            continue;
        }
        if line.starts_with("@@ ") {
            let file = files
                .last_mut()
                .ok_or_else(|| invalid(index, "hunk before file header"))?;
            let (hunk, next) = parse_hunk(&lines, index)?;
            file.hunks.push(hunk);
            index = next;
            continue;
        }
        index += 1;
    }
    if files.is_empty() {
        return Err(HarnessError::invalid(
            "unified diff contains no file headers",
        ));
    }
    if let Some(file) = files.iter().find(|f| f.hunks.is_empty()) {
        return Err(HarnessError::invalid(format!(
            "diff for {} has no hunks",
            file.target().unwrap_or("?")
        )));
    }
    Ok(files)
}

fn parse_hunk(lines: &[&str], start: usize) -> HarnessResult<(Hunk, usize)> {
    let (old_start, old_len, new_start, new_len) = parse_hunk_header(lines[start], start)?;
    let mut hunk = Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        lines: Vec::new(),
        old_no_eol: false,
        new_no_eol: false,
    };
    let (mut old_seen, mut new_seen) = (0usize, 0usize);
    let mut index = start + 1;
    while old_seen < old_len || new_seen < new_len {
        let Some(raw) = lines.get(index) else {
            return Err(invalid(index, "hunk ends early"));
        };
        let parsed = match raw.chars().next() {
            Some(' ') => HunkLine::Context(raw[1..].to_string()),
            None => HunkLine::Context(String::new()),
            Some('-') => HunkLine::Remove(raw[1..].to_string()),
            Some('+') => HunkLine::Add(raw[1..].to_string()),
            Some('\\') => {
                mark_no_eol(&mut hunk, index)?;
                index += 1;
                continue;
            }
            Some(_) => return Err(invalid(index, "unexpected line inside hunk")),
        };
        match parsed {
            HunkLine::Context(_) => {
                old_seen += 1;
                new_seen += 1;
            }
            HunkLine::Remove(_) => old_seen += 1,
            HunkLine::Add(_) => new_seen += 1,
        }
        if old_seen > old_len || new_seen > new_len {
            return Err(invalid(index, "hunk longer than its header"));
        }
        hunk.lines.push(parsed);
        index += 1;
    }
    while lines.get(index).is_some_and(|l| l.starts_with('\\')) {
        mark_no_eol(&mut hunk, index)?;
        index += 1;
    }
    Ok((hunk, index))
}

fn mark_no_eol(hunk: &mut Hunk, index: usize) -> HarnessResult<()> {
    match hunk.lines.last() {
        Some(HunkLine::Context(_)) => {
            hunk.old_no_eol = true;
            hunk.new_no_eol = true;
        }
        Some(HunkLine::Remove(_)) => hunk.old_no_eol = true,
        Some(HunkLine::Add(_)) => hunk.new_no_eol = true,
        None => return Err(invalid(index, "no-newline marker before any line")),
    }
    Ok(())
}

pub(crate) struct TextLines {
    pub lines: Vec<String>,
    pub eol: &'static str,
    pub trailing_newline: bool,
}

impl TextLines {
    pub fn split(text: &str) -> Self {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let trailing_newline = text.ends_with('\n');
        let mut lines: Vec<String> = text
            .split('\n')
            .map(|l| {
                if eol == "\r\n" {
                    l.strip_suffix('\r').unwrap_or(l).to_string()
                } else {
                    l.to_string()
                }
            })
            .collect();
        if trailing_newline || text.is_empty() {
            lines.pop();
        }
        Self {
            lines,
            eol,
            trailing_newline,
        }
    }

    pub fn join(&self) -> String {
        let mut out = self.lines.join(self.eol);
        if self.trailing_newline && !self.lines.is_empty() {
            out.push_str(self.eol);
        }
        out
    }
}

pub fn apply(original: Option<&str>, patch: &FilePatch) -> HarnessResult<Option<String>> {
    let path = patch.target()?.to_string();
    let fail = |detail: String| HarnessError::invalid(format!("{path}: {detail}"));
    match (original, patch.creates()) {
        (Some(_), true) => return Err(fail("diff creates a file that already exists".into())),
        (None, false) => return Err(fail("diff modifies a file that does not exist".into())),
        _ => {}
    }
    let mut text = TextLines::split(original.unwrap_or(""));
    let crlf = text.eol == "\r\n";
    let source = std::mem::take(&mut text.lines);
    let mut output: Vec<String> = Vec::with_capacity(source.len());
    let mut cursor = 0usize;
    for (number, hunk) in patch.hunks.iter().enumerate() {
        let start = if hunk.old_len == 0 {
            hunk.old_start
        } else {
            hunk.old_start
                .checked_sub(1)
                .ok_or_else(|| fail(format!("hunk {} starts at line 0", number + 1)))?
        };
        if start < cursor || start > source.len() {
            return Err(fail(format!(
                "hunk {} is out of order or past the end",
                number + 1
            )));
        }
        output.extend(source[cursor..start].iter().cloned());
        let mut position = start;
        for line in &hunk.lines {
            match line {
                HunkLine::Context(expected) | HunkLine::Remove(expected) => {
                    let expected = if crlf {
                        expected.strip_suffix('\r').unwrap_or(expected)
                    } else {
                        expected.as_str()
                    };
                    match source.get(position) {
                        Some(actual) if actual == expected => {}
                        Some(actual) => {
                            return Err(fail(format!(
                                "hunk {} does not match line {}: expected {expected:?}, found {actual:?}",
                                number + 1,
                                position + 1
                            )))
                        }
                        None => {
                            return Err(fail(format!(
                                "hunk {} runs past the end of the file",
                                number + 1
                            )))
                        }
                    }
                    if let HunkLine::Context(_) = line {
                        output.push(expected.to_string());
                    }
                    position += 1;
                }
                HunkLine::Add(added) => {
                    let added = if crlf {
                        added.strip_suffix('\r').unwrap_or(added)
                    } else {
                        added.as_str()
                    };
                    output.push(added.to_string());
                }
            }
        }
        if position == source.len() {
            if original.is_some() && hunk.old_len > 0 && hunk.old_no_eol == text.trailing_newline {
                return Err(fail(format!(
                    "hunk {} disagrees with the file about the final newline",
                    number + 1
                )));
            }
            text.trailing_newline = !hunk.new_no_eol;
        }
        cursor = position;
    }
    output.extend(source[cursor..].iter().cloned());
    if patch.deletes() {
        if !output.is_empty() {
            return Err(fail("deletion diff leaves content behind".into()));
        }
        return Ok(None);
    }
    text.lines = output;
    Ok(Some(text.join()))
}
