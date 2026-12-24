//! Reads `git diff` output and recovers the previous text of each changed file.

use std::fmt;

/// A changed file with the text it had before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// `None` for a new file.
    pub old_path: Option<String>,
    /// `None` for a deleted file.
    pub new_path: Option<String>,
    /// `None` when there was no previous text or it cannot be shown, as for a binary file.
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Change {
    /// The current path, or the last one of a deleted file.
    pub fn path(&self) -> &str {
        self.new_path
            .as_deref()
            .or(self.old_path.as_deref())
            .unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffError {
    /// A header or hunk does not follow the unified format.
    Malformed { line: usize },
    /// The current text is not the one the diff was made from.
    Mismatch { path: String },
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { line } => write!(f, "line {line} of the diff is malformed"),
            Self::Mismatch { path } => write!(f, "{path} does not match the diff"),
        }
    }
}

impl std::error::Error for DiffError {}

struct Hunk<'d> {
    new_start: usize,
    old_left: usize,
    new_left: usize,
    lines: Vec<(char, &'d str)>,
    old_unterminated: bool,
}

#[derive(Default)]
struct FileDiff<'d> {
    old_path: Option<String>,
    new_path: Option<String>,
    created: bool,
    deleted: bool,
    binary: bool,
    hunks: Vec<Hunk<'d>>,
}

fn unquote(path: &str) -> String {
    let Some(inner) = path
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return path.to_string();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut rest = inner.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        rest = tail;
        if first != b'\\' {
            bytes.push(first);
            continue;
        }
        let octal = tail.get(..3).filter(|digits| {
            digits.iter().all(|digit| matches!(digit, b'0'..=b'7')) && digits[0] <= b'3'
        });
        if let Some(digits) = octal {
            bytes.push(digits.iter().fold(0, |sum, digit| sum * 8 + (digit - b'0')));
            rest = &tail[3..];
        } else if let Some((&escaped, tail)) = tail.split_first() {
            bytes.push(match escaped {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                other => other,
            });
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn side(path: &str, prefix: &str) -> Option<String> {
    let path = unquote(path.trim_end_matches(['\t', '\r']));
    (path != "/dev/null").then(|| path.strip_prefix(prefix).unwrap_or(&path).to_string())
}

/// Splits `a/x b/x`. Git prints both names only when neither a rename nor a hunk header follows.
fn header_paths(rest: &str) -> Option<(String, String)> {
    if rest.starts_with('"') {
        let middle = rest.find("\" ")? + 1;
        return Some((
            side(&rest[..middle], "a/")?,
            side(&rest[middle + 1..], "b/")?,
        ));
    }
    let middle = rest.len() / 2;
    let same = rest.is_char_boundary(middle)
        && rest.as_bytes().get(middle) == Some(&b' ')
        && rest.get(2..middle) == rest.get(middle + 3..);
    let middle = if same { middle } else { rest.find(" b/")? };
    Some((
        side(&rest[..middle], "a/")?,
        side(&rest[middle + 1..], "b/")?,
    ))
}

fn range(text: &str) -> Option<(usize, usize)> {
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}

fn hunk_header(line: &str) -> Option<Hunk<'_>> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let (_, old_left) = range(parts.next()?)?;
    let (new_start, new_left) = range(parts.next()?.strip_prefix('+')?)?;
    Some(Hunk {
        new_start,
        old_left,
        new_left,
        lines: Vec::new(),
        old_unterminated: false,
    })
}

fn parse(diff: &str) -> Result<Vec<FileDiff<'_>>, DiffError> {
    let mut files: Vec<FileDiff<'_>> = Vec::new();
    for (index, line) in diff.split('\n').enumerate() {
        let malformed = || DiffError::Malformed { line: index + 1 };
        if let Some(hunk) = files.last_mut().and_then(|file| file.hunks.last_mut()) {
            if line.starts_with('\\') {
                hunk.old_unterminated |= matches!(hunk.lines.last(), Some((' ' | '-', _)));
                continue;
            }
            if hunk.old_left > 0 || hunk.new_left > 0 {
                let mark = line.chars().next().unwrap_or(' ');
                let (old, new) = match mark {
                    ' ' => (1, 1),
                    '-' => (1, 0),
                    '+' => (0, 1),
                    _ => return Err(malformed()),
                };
                hunk.old_left = hunk.old_left.checked_sub(old).ok_or_else(malformed)?;
                hunk.new_left = hunk.new_left.checked_sub(new).ok_or_else(malformed)?;
                hunk.lines.push((mark, line.get(1..).unwrap_or("")));
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let (old_path, new_path) = header_paths(rest.trim_end_matches('\r')).unzip();
            files.push(FileDiff {
                old_path,
                new_path,
                ..FileDiff::default()
            });
            continue;
        }
        if line.starts_with("--- ") && files.last().is_none_or(|file| !file.hunks.is_empty()) {
            files.push(FileDiff::default());
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@ ") {
            file.hunks.push(hunk_header(line).ok_or_else(malformed)?);
        } else if let Some(path) = line.strip_prefix("--- ") {
            file.old_path = side(path, "a/");
        } else if let Some(path) = line.strip_prefix("+++ ") {
            file.new_path = side(path, "b/");
        } else if let Some(path) = line.strip_prefix("rename from ") {
            file.old_path = side(path, "");
        } else if let Some(path) = line.strip_prefix("rename to ") {
            file.new_path = side(path, "");
        } else if line.starts_with("copy from ") {
            file.created = true;
        } else if let Some(path) = line.strip_prefix("copy to ") {
            file.new_path = side(path, "");
        } else if line.starts_with("new file mode") {
            file.created = true;
        } else if line.starts_with("deleted file mode") {
            file.deleted = true;
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
        }
    }
    let unfinished = files
        .iter()
        .flat_map(|file| &file.hunks)
        .any(|hunk| hunk.old_left > 0 || hunk.new_left > 0);
    if unfinished {
        return Err(DiffError::Malformed {
            line: diff.split('\n').count(),
        });
    }
    Ok(files)
}

/// Undoes the hunks on the current text. `None` means the text is not the one in the diff.
fn reverse(hunks: &[Hunk<'_>], after: &str) -> Option<String> {
    let lines: Vec<&str> = after.split_inclusive('\n').collect();
    let content = |line: &str| line.strip_suffix('\n').unwrap_or(line).to_string();
    let mut before = String::with_capacity(after.len());
    let mut at = 0;
    for hunk in hunks {
        let has_new = hunk.lines.iter().any(|(mark, _)| *mark != '-');
        let start = if has_new {
            hunk.new_start.checked_sub(1)?
        } else {
            hunk.new_start
        };
        before.extend(lines.get(at..start)?.iter().copied());
        at = start;
        let last_old = hunk.lines.iter().rposition(|(mark, _)| *mark != '+');
        for (index, (mark, text)) in hunk.lines.iter().enumerate() {
            if *mark != '-' {
                if content(lines.get(at)?) != *text {
                    return None;
                }
                at += 1;
            }
            if *mark != '+' {
                before.push_str(text);
                if !(hunk.old_unterminated && Some(index) == last_old) {
                    before.push('\n');
                }
            }
        }
    }
    before.extend(lines.get(at..)?.iter().copied());
    Some(before)
}

/// Reads a unified diff. `read` returns the current text of a path, after the change.
///
/// A path that `read` cannot provide yields a [`Change`] without texts.
pub fn changes(
    diff: &str,
    mut read: impl FnMut(&str) -> Option<String>,
) -> Result<Vec<Change>, DiffError> {
    parse(diff)?
        .into_iter()
        .map(|file| {
            let old_path = file.old_path.filter(|_| !file.created);
            let new_path = file.new_path.filter(|_| !file.deleted);
            let after = new_path
                .as_deref()
                .filter(|_| !file.binary)
                .and_then(&mut read);
            let text = match (&new_path, &after) {
                (None, _) => Some(""),
                (Some(_), after) => after.as_deref(),
            };
            let before = match (&old_path, text) {
                (Some(path), Some(text)) if !file.binary => Some(
                    reverse(&file.hunks, text).ok_or_else(|| DiffError::Mismatch {
                        path: new_path.clone().unwrap_or_else(|| path.clone()),
                    })?,
                ),
                _ => None,
            };
            Ok(Change {
                old_path,
                new_path,
                before,
                after,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(diff: &str, after: &str) -> Change {
        let mut found = changes(diff, |_| Some(after.to_string())).unwrap();
        assert_eq!(found.len(), 1);
        found.remove(0)
    }

    #[test]
    fn hunks_are_undone_with_and_without_context() {
        let diff = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,3 +1,3 @@ fn\n a\n-b\n+B\n c\n@@ -5 +4,0 @@\n-e\n@@ -7,0 +7 @@\n+new\n";
        let change = one(diff, "a\nB\nc\nd\nf\ng\nnew\n");
        assert_eq!(change.before.as_deref(), Some("a\nb\nc\nd\ne\nf\ng\n"));
        assert_eq!(change.path(), "x.rs");
    }

    #[test]
    fn a_missing_final_newline_is_restored() {
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n";
        assert_eq!(one(diff, "new\n").before.as_deref(), Some("old"));
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file\n";
        assert_eq!(one(diff, "new").before.as_deref(), Some("old\n"));
    }

    #[test]
    fn created_deleted_renamed_and_binary_files_are_told_apart() {
        let diff = "diff --git a/n.rs b/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1 @@\n+x\n";
        let change = one(diff, "x\n");
        assert_eq!((change.old_path, change.before), (None, None));
        let diff = "diff --git a/d.rs b/d.rs\ndeleted file mode 100644\n--- a/d.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-x\n-y\n";
        let change = one(diff, "unused");
        assert_eq!(change.new_path, None);
        assert_eq!(change.before.as_deref(), Some("x\ny\n"));
        let diff = "diff --git a/o.rs b/p q.rs\nsimilarity index 100%\nrename from o.rs\nrename to p q.rs\n";
        let change = one(diff, "same\n");
        assert_eq!(change.old_path.as_deref(), Some("o.rs"));
        assert_eq!(change.new_path.as_deref(), Some("p q.rs"));
        assert_eq!(change.before.as_deref(), Some("same\n"));
        let diff = "diff --git a/i.png b/i.png\nindex 1..2 100644\nBinary files a/i.png and b/i.png differ\n";
        let change = one(diff, "ignored");
        assert_eq!(
            (change.path(), &change.before, &change.after),
            ("i.png", &None, &None)
        );
    }

    #[test]
    fn quoted_paths_and_lines_that_look_like_headers_are_read() {
        let diff = "diff --git \"a/\\355\\225\\234.py\" \"b/\\355\\225\\234.py\"\n--- \"a/\\355\\225\\234.py\"\n+++ \"b/\\355\\225\\234.py\"\n@@ -1,2 +1 @@\n--- a/fake\n keep\n";
        let change = one(diff, "keep\n");
        assert_eq!(change.path(), "한.py");
        assert_eq!(change.before.as_deref(), Some("-- a/fake\nkeep\n"));
    }

    #[test]
    fn a_text_that_is_not_the_one_in_the_diff_is_refused() {
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n";
        let mismatch = changes(diff, |_| Some("other\n".into())).unwrap_err();
        assert_eq!(mismatch.to_string(), "x does not match the diff");
        assert!(changes("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n", |_| None).is_err());
        assert!(changes("--- a/x\n+++ b/x\n@@ broken @@\n", |_| None).is_err());
    }
}
