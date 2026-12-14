use std::sync::OnceLock;

use fancy_regex::{Error, Regex};

pub(super) type Pattern = Result<&'static Regex, &'static Error>;
pub(super) type PatternCell = OnceLock<Result<Regex, Error>>;

pub(super) fn compiled(cell: &'static PatternCell, pattern: &str) -> Pattern {
    cell.get_or_init(|| Regex::new(pattern)).as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_static_patterns_return_the_cached_error() {
        static INVALID: PatternCell = PatternCell::new();
        let first = compiled(&INVALID, "[").expect_err("invalid expression");
        let second = compiled(&INVALID, "[").expect_err("same expression");
        assert!(std::ptr::eq(first, second));
    }
}
