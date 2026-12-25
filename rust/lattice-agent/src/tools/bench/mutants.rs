//! Small defects put into a source file, one at a time.

use std::ops::Range;

use lattice_code_grammar::{CodeLanguage, Node, Parser};

/// One defect: what to put in place of a part of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Mutant {
    pub at: Range<usize>,
    pub with: String,
}

impl Mutant {
    pub(super) fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len() + self.with.len());
        out.push_str(&text[..self.at.start]);
        out.push_str(&self.with);
        out.push_str(&text[self.at.end..]);
        out
    }
}

pub(super) fn parse(language: CodeLanguage, text: &str) -> Option<lattice_code_grammar::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language.language()).ok()?;
    let tree = parser.parse(text, None)?;
    (!tree.root_node().has_error()).then_some(tree)
}

pub(super) fn walk<'t>(node: Node<'t>, visit: &mut dyn FnMut(Node<'t>)) {
    visit(node);
    let mut cursor = node.walk();
    let children: Vec<Node<'t>> = node.children(&mut cursor).collect();
    for child in children {
        walk(child, visit);
    }
}

/// Every defect for `text`, or none when it does not parse.
pub(super) fn mutants(language: CodeLanguage, text: &str) -> Vec<Mutant> {
    let Some(tree) = parse(language, text) else {
        return Vec::new();
    };
    let python = language == CodeLanguage::Python;
    let mut found = Vec::new();
    walk(tree.root_node(), &mut |node| {
        if let Some(with) = replacement(node, text, python) {
            found.push(Mutant {
                at: node.byte_range(),
                with,
            });
        }
    });
    found
}

fn replacement(node: Node<'_>, text: &str, python: bool) -> Option<String> {
    let kind = node.kind();
    let parent = node.parent().map_or("", |parent| parent.kind());
    if node.child_count() == 0 && !node.is_named() {
        return operator(kind, parent).map(str::to_string);
    }
    match kind {
        "true" => Some(if python { "False" } else { "false" }.into()),
        "false" => Some(if python { "True" } else { "true" }.into()),
        "number" | "integer" | "float" => Some(format!("({} + 1)", text.get(node.byte_range())?)),
        "string" => string(node, text, parent),
        "return_statement" if node.named_child_count() > 0 => Some(
            if python {
                "return None"
            } else {
                "return null;"
            }
            .into(),
        ),
        "expression_statement" => {
            let inner = node.named_child(0)?.kind();
            let acts = matches!(
                inner,
                "call_expression"
                    | "call"
                    | "assignment"
                    | "assignment_expression"
                    | "augmented_assignment"
                    | "augmented_assignment_expression"
                    | "update_expression"
            );
            acts.then(|| if python { "pass" } else { ";" }.into())
        }
        _ if parent == "arrow_function" && is_body(node) && kind != "statement_block" => {
            Some("null".into())
        }
        _ => None,
    }
}

fn is_body(node: Node<'_>) -> bool {
    node.parent()
        .and_then(|parent| parent.child_by_field_name("body"))
        .is_some_and(|body| body.id() == node.id())
}

fn string(node: Node<'_>, text: &str, parent: &str) -> Option<String> {
    let names_something = matches!(
        parent,
        "import_statement" | "export_statement" | "expression_statement" | "literal_type"
    );
    let written = text.get(node.byte_range())?;
    (!names_something && written.chars().count() > 2 && !written.starts_with(['f', 'F']))
        .then(|| "\"\"".into())
}

fn operator(kind: &str, parent: &str) -> Option<&'static str> {
    let calculates = matches!(
        parent,
        "binary_expression"
            | "binary_operator"
            | "boolean_operator"
            | "comparison_operator"
            | "augmented_assignment"
            | "augmented_assignment_expression"
    );
    if !calculates {
        return None;
    }
    Some(match kind {
        "==" => "!=",
        "!=" => "==",
        "===" => "!==",
        "!==" => "===",
        "<" => ">=",
        ">" => "<=",
        "<=" => ">",
        ">=" => "<",
        "+" => "-",
        "-" => "+",
        "*" => "/",
        "/" | "//" | "%" => "*",
        "+=" => "-=",
        "-=" => "+=",
        "*=" => "/=",
        "/=" => "*=",
        "&&" => "||",
        "||" | "??" => "&&",
        "and" => "or",
        "or" => "and",
        "in" => "not in",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(language: CodeLanguage, text: &str) -> Vec<String> {
        mutants(language, text)
            .iter()
            .map(|mutant| mutant.apply(text))
            .collect()
    }

    #[test]
    fn a_defect_changes_one_place_and_still_parses() {
        let text = "import { x } from './x.js';\n// 합계 1 + 1\nexport function 합계(a, b) {\n  if (a < b && b > 0) { x(a); }\n  return a + b;\n}\nexport const 두배 = (n) => n * 2;\n";
        let changed = all(CodeLanguage::JavaScript, text);
        for expected in [
            "a >= b",
            "b <= 0",
            "||",
            "return null;",
            "a - b",
            "=> null",
            "n / 2",
        ] {
            assert!(
                changed.iter().any(|text| text.contains(expected)),
                "{expected}"
            );
        }
        for text in &changed {
            assert!(parse(CodeLanguage::JavaScript, text).is_some(), "{text}");
            assert!(text.contains("'./x.js'") && text.contains("합계 1 + 1"));
        }
    }

    #[test]
    fn python_keeps_its_indentation_and_its_documentation() {
        let text = "def 할인(가격, 등급):\n    \"\"\"설명\"\"\"\n    if 등급 == 'vip' and 가격 >= 100:\n        return 가격 * 0.9\n    return 가격\n";
        let changed = all(CodeLanguage::Python, text);
        for expected in ["!=", " or ", "< 100", "return None", "/ 0.9", "== \"\""] {
            assert!(
                changed.iter().any(|text| text.contains(expected)),
                "{expected}"
            );
        }
        for text in &changed {
            assert!(parse(CodeLanguage::Python, text).is_some(), "{text}");
            assert!(text.contains("\"\"\"설명\"\"\""));
        }
    }

    #[test]
    fn a_type_argument_is_not_a_comparison() {
        let changed = all(CodeLanguage::TypeScript, "const a: Array<string> = [];\n");
        assert!(changed.is_empty(), "{changed:?}");
    }

    #[test]
    fn text_that_does_not_parse_has_no_defects_to_offer() {
        assert!(mutants(CodeLanguage::Python, "def (:\n").is_empty());
    }
}
