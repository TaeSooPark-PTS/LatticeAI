//! Tokens of LaTeX and whether they form a whole formula.

/// Parts of a formula: commands, brackets, signs and letters, without spaces.
pub fn tokens(latex: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = latex.trim_start();
    while let Some(first) = rest.chars().next() {
        let length = if first == '\\' {
            let name = rest[1..]
                .find(|sign: char| !sign.is_ascii_alphabetic())
                .unwrap_or(rest.len() - 1);
            let sign = rest[1..].chars().next().map_or(0, char::len_utf8);
            1 + if name == 0 { sign } else { name }
        } else {
            first.len_utf8()
        };
        found.push(&rest[..length]);
        rest = rest[length..].trim_start();
    }
    found
}

/// Functions that are written like the letters of their names.
const NAMES: [&str; 25] = [
    "\\sin", "\\cos", "\\tan", "\\cot", "\\sec", "\\csc", "\\log", "\\ln", "\\lim", "\\exp",
    "\\max", "\\min", "\\arcsin", "\\arccos", "\\arctan", "\\sinh", "\\cosh", "\\tanh", "\\det",
    "\\dim", "\\sup", "\\inf", "\\gcd", "\\deg", "\\ker",
];

/// The tokens without what cannot be seen on paper: spaces, stretched brackets, upright letters,
/// names of functions instead of their letters, braces around a single sign, and other names of
/// the same sign.
pub fn seen(latex: &str) -> Vec<&str> {
    let hidden = [
        "\\left",
        "\\right",
        "\\,",
        "\\!",
        "\\;",
        "\\:",
        "\\ ",
        "\\quad",
        "\\qquad",
        "~",
        "\\limits",
        "\\displaystyle",
        "\\mathrm",
        "\\mathit",
        "\\rm",
        "\\it",
    ];
    let all = tokens(latex).into_iter();
    let mut found: Vec<&str> = all
        .filter(|token| !hidden.contains(token))
        .flat_map(|token| match token {
            "\\ldots" | "\\dots" => vec!["."; 3],
            name if NAMES.contains(&name) => (1..name.len()).map(|at| &name[at..=at]).collect(),
            token => vec![token],
        })
        .collect();
    for token in &mut found {
        *token = match *token {
            "\\le" => "\\leq",
            "\\ge" => "\\geq",
            "\\ne" => "\\neq",
            "\\to" => "\\rightarrow",
            "\\lbrack" => "[",
            "\\rbrack" => "]",
            "\\vert" | "\\mid" => "|",
            token => token,
        };
    }
    let mut at = 0;
    while at + 2 < found.len() {
        if found[at] == "{" && found[at + 1] != "{" && found[at + 2] == "}" {
            found.remove(at + 2);
            found.remove(at);
        } else {
            at += 1;
        }
    }
    found
}

/// The first thing that keeps the formula from being whole.
pub fn problem(latex: &str) -> Option<String> {
    let tokens = tokens(latex);
    if tokens.is_empty() {
        return Some("the formula is empty".into());
    }
    let mut open: Vec<String> = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let close = match tokens[at] {
            "{" | "\\left" => {
                open.push(tokens[at].into());
                None
            }
            "}" => Some("{".to_owned()),
            "\\right" => Some("\\left".to_owned()),
            token @ ("\\begin" | "\\end") => {
                let length = tokens[at + 1..].iter().position(|token| *token == "}");
                let Some(length) = length.filter(|_| tokens.get(at + 1) == Some(&"{")) else {
                    return Some(format!("`{token}` has no name"));
                };
                let name = format!("\\begin{{{}}}", tokens[at + 2..=at + length].concat());
                at += length + 1;
                if token == "\\begin" {
                    open.push(name);
                    None
                } else {
                    Some(name)
                }
            }
            "&" | "\\\\" if !open.iter().any(|part| part.starts_with("\\begin")) => {
                return Some(format!("`{}` stands outside of a matrix", tokens[at]));
            }
            "^" | "_" | "\\sqrt" | "\\frac" | "\\dfrac" | "\\tfrac" | "\\binom" => {
                let needed = if ["^", "_", "\\sqrt"].contains(&tokens[at]) {
                    1
                } else {
                    2
                };
                let mut next = at + 1;
                if tokens[at] == "\\sqrt" && tokens.get(next) == Some(&"[") {
                    let end = tokens[next..].iter().position(|token| *token == "]");
                    next = end.map_or(tokens.len(), |end| next + end + 1);
                }
                if !(0..needed).all(|_| argument(&tokens, &mut next)) {
                    return Some(format!("`{}` lacks a part", tokens[at]));
                }
                None
            }
            _ => None,
        };
        if let Some(wanted) = close {
            if open.pop().as_ref() != Some(&wanted) {
                return Some(format!(
                    "`{}` closes nothing",
                    tokens[at.min(tokens.len() - 1)]
                ));
            }
        }
        at += 1;
    }
    open.pop().map(|part| format!("`{part}` is never closed"))
}

/// Steps over one argument.
fn argument(tokens: &[&str], at: &mut usize) -> bool {
    let mut depth = 0;
    while let Some(token) = tokens.get(*at) {
        *at += 1;
        match *token {
            "{" => depth += 1,
            "}" if depth == 0 => return false,
            "}" => depth -= 1,
            "&" | "\\\\" | "^" | "_" if depth == 0 => return false,
            _ => {}
        }
        if depth == 0 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_formulas_pass() {
        for latex in [
            r"\frac{a_1+b^{2}}{\sqrt[3]{x}}",
            r"\left( \begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix} \right)",
            r"\sum_{i=1}^n x_i \leq \text{합계}",
            r"\frac12 \{ x \}",
        ] {
            assert_eq!(problem(latex), None, "{latex}");
        }
    }

    #[test]
    fn broken_formulas_are_named() {
        for (latex, part) in [
            ("", "empty"),
            (r"\frac{a}", "lacks"),
            (r"x^", "lacks"),
            (r"{x", "never closed"),
            (r"x}", "closes nothing"),
            (r"\left( x", "never closed"),
            (r"\begin{matrix} 1 & 2 \end{pmatrix}", "closes nothing"),
            (r"\begin", "no name"),
            (r"\end{", "no name"),
            (r"1 & 2", "outside"),
            (r"\sqrt[3", "lacks"),
        ] {
            let found = problem(latex);

            assert!(
                found.as_ref().is_some_and(|found| found.contains(part)),
                "{latex}: {found:?}"
            );
        }
    }

    #[test]
    fn what_paper_does_not_show_is_the_same() {
        let same = [
            (r"\left( x^{2} \right)", "(x^2)"),
            (r"\mathrm { X - X }", "{X-X}"),
            (r"\int \! d t \, \sqrt { a }", r"\int dt\sqrt a"),
            (r"a \le b", r"a \leq b"),
            (r"\sin x_{1},\ldots", r"sin x_1,..."),
        ];
        for (one, other) in same {
            assert_eq!(seen(one), seen(other));
        }
        assert_ne!(seen("x^{2y}"), seen("x^2y"));
        assert_ne!(seen(r"\ldots"), seen(r"\cdots"));
    }

    #[test]
    fn spaces_do_not_count() {
        assert_eq!(tokens(r"\alpha x^{ 2 }"), tokens(r"\alpha  x ^{2}"));
        assert_eq!(tokens(r"\,한 글"), ["\\,", "한", "글"]);
    }
}
