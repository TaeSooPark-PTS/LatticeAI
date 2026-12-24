use super::symbols::{command_for, is_function, is_word_letter};
use super::Node;

/// Writes a tree as LaTeX. Equal trees give equal text, and reading the text gives the tree back.
pub fn to_latex(node: &Node) -> String {
    let mut output = String::new();
    match node {
        Node::Row(parts) => all(parts, &mut output),
        _ => write(node, &mut output),
    }
    output
}

/// Adds one piece, with a space where it would otherwise join the piece before it.
fn push(output: &mut String, piece: &str) {
    let letters = output
        .bytes()
        .rev()
        .take_while(u8::is_ascii_alphabetic)
        .count();
    let before = output.len() - letters;
    let after_command = letters > 0 && output[..before].ends_with('\\');
    let first = piece.chars().next();
    let last = output.chars().next_back();
    let joins = (after_command && first.is_some_and(|ch| ch.is_ascii_alphabetic()))
        || (first.is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
            && last.is_some_and(|ch| ch.is_ascii_digit() || ch == '.'))
        || (first.is_some_and(is_word_letter) && last.is_some_and(is_word_letter));
    if joins {
        output.push(' ');
    }
    output.push_str(piece);
}

fn all(parts: &[Node], output: &mut String) {
    for part in parts {
        write(part, output);
    }
}

fn group(node: &Node, output: &mut String) {
    output.push('{');
    match node {
        Node::Row(parts) => all(parts, output),
        _ => write(node, output),
    }
    output.push('}');
}

pub(super) fn bracket(text: &str) -> String {
    match text {
        "" => ".".into(),
        "[" | "]" | "|" | "<" | ">" => text.into(),
        _ => symbol(text),
    }
}

fn symbol(text: &str) -> String {
    match (text, command_for(text)) {
        ("[" | "]" | "<" | ">" | ":" | "|", _) | (_, None) => text.into(),
        (_, Some(command)) => format!("\\{command}"),
    }
}

fn escaped(text: &str) -> String {
    let mut output = String::new();
    for ch in text.chars() {
        match ch {
            '$' | '%' | '&' | '#' | '_' | '{' | '}' => {
                output.push('\\');
                output.push(ch);
            }
            '\\' => output.push_str("\\textbackslash{}"),
            '^' => output.push_str("\\textasciicircum{}"),
            '~' => output.push_str("\\textasciitilde{}"),
            _ => output.push(ch),
        }
    }
    output
}

/// A base that needs braces so that a script lands on all of it.
fn base(node: &Node, output: &mut String) {
    let single = match node {
        Node::Number(text) => text.len() == 1 || !output.ends_with(|ch: char| ch.is_ascii_digit()),
        Node::Identifier(_)
        | Node::Operator(_)
        | Node::Function(_)
        | Node::Styled { .. }
        | Node::Root { .. }
        | Node::Fraction { .. }
        | Node::Fenced { .. }
        | Node::Matrix { .. }
        | Node::Text(_) => true,
        _ => false,
    };
    if single {
        write(node, output);
    } else {
        group(node, output);
    }
}

fn scripts(sub: Option<&Node>, sup: Option<&Node>, output: &mut String) {
    for (mark, part) in [('_', sub), ('^', sup)] {
        if let Some(part) = part {
            output.push(mark);
            group(part, output);
        }
    }
}

fn write(node: &Node, output: &mut String) {
    match node {
        Node::Row(_) => group(node, output),
        Node::Identifier(text) => {
            let word = text.chars().count() > 1 && text.is_ascii();
            if word {
                push(output, &format!("\\mathrm{{{text}}}"));
            } else {
                push(output, &symbol(text));
            }
        }
        Node::Number(text) | Node::Raw(text) | Node::Space(text) => push(output, text),
        Node::Operator(text) => push(output, &symbol(text)),
        Node::Function(name) if is_function(name) => push(output, &format!("\\{name}")),
        Node::Function(name) if name == "mod" => push(output, "\\bmod"),
        Node::Function(name) => {
            let (star, name) = match name.strip_suffix('*') {
                Some(name) => ("*", name),
                None => ("", name.as_str()),
            };
            push(output, &format!("\\operatorname{star}{{{name}}}"));
        }
        Node::Text(text) => push(output, &format!("\\text{{{}}}", escaped(text))),
        Node::Fraction { kind, over, under } if kind == "atop" => {
            output.push('{');
            group(over, output);
            push(output, "\\atop");
            group(under, output);
            output.push('}');
        }
        Node::Fraction { kind, over, under } => {
            push(output, &format!("\\{kind}"));
            group(over, output);
            group(under, output);
        }
        Node::Root { index, body } => {
            push(output, "\\sqrt");
            if let Some(index) = index {
                output.push('[');
                group(index, output);
                output.push(']');
            }
            group(body, output);
        }
        Node::Script {
            base: inner,
            sub,
            sup,
        } => {
            base(inner, output);
            scripts(sub.as_deref(), sup.as_deref(), output);
        }
        Node::Limits {
            base: inner,
            under,
            over,
        } => match &**inner {
            Node::Operator(_) | Node::Function(_) => {
                base(inner, output);
                let implied = matches!(&**inner, Node::Function(name) if name.ends_with('*'));
                if !implied {
                    output.push_str("\\limits");
                }
                scripts(under.as_deref(), over.as_deref(), output);
            }
            _ => {
                if let Some(over) = over {
                    push(output, "\\overset");
                    group(over, output);
                    output.push('{');
                }
                if let Some(under) = under {
                    push(output, "\\underset");
                    group(under, output);
                }
                group(inner, output);
                if over.is_some() {
                    output.push('}');
                }
            }
        },
        Node::Fenced { open, close, body } => {
            push(output, "\\left");
            push(output, &bracket(open));
            match &**body {
                Node::Row(parts) => all(parts, output),
                body => write(body, output),
            }
            push(output, "\\right");
            push(output, &bracket(close));
        }
        Node::Styled { name, body } => {
            push(output, &format!("\\{name}"));
            match &**body {
                Node::Text(text) if name.starts_with("text") => {
                    output.push('{');
                    output.push_str(&escaped(text));
                    output.push('}');
                }
                body => group(body, output),
            }
        }
        Node::Matrix {
            kind,
            columns,
            rows,
        } => {
            push(output, &format!("\\begin{{{kind}}}"));
            if let Some(columns) = columns {
                output.push('{');
                output.push_str(columns);
                output.push('}');
            }
            for (index, cells) in rows.iter().enumerate() {
                if index > 0 {
                    output.push_str("\\\\");
                }
                for (index, cell) in cells.iter().enumerate() {
                    if index > 0 {
                        output.push('&');
                    }
                    let start = output.len();
                    match cell {
                        Node::Row(parts) => all(parts, output),
                        cell => write(cell, output),
                    }
                    // WHY: LaTeX would take this start of a line as an option of the line break.
                    if output[..start].ends_with("\\\\") && output[start..].starts_with(['[', '*'])
                    {
                        output.insert_str(start, "[0pt]");
                    }
                }
            }
            if rows.last().is_some_and(
                |cells| matches!(cells.as_slice(), [Node::Row(parts)] if parts.is_empty()),
            ) && rows.len() > 1
            {
                output.push_str("\\\\");
            }
            output.push_str(&format!("\\end{{{kind}}}"));
        }
    }
}
