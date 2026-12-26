use super::defs::{children, text};
use super::{Import, ImportKind};
use crate::{CodeLanguage, Node};

fn import(kind: ImportKind, module: &str, name: Option<&str>, local: Option<&str>) -> Import {
    Import {
        kind,
        module: module.to_string(),
        name: name.map(str::to_string),
        local: local.map(str::to_string),
        reexported: false,
        from: 0,
    }
}

fn unquote(raw: &str) -> &str {
    raw.trim_matches(['"', '\'', '`', '<', '>'])
}

/// Reads the imports of a statement, or `None` when the node is not an import.
pub(super) fn imports(language: CodeLanguage, node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    match language {
        CodeLanguage::Rust => rust(node, source),
        CodeLanguage::Python => python(node, source),
        CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript => {
            script(node, source)
        }
        CodeLanguage::Go => (node.kind() == "import_spec").then(|| {
            let path = node
                .child_by_field_name("path")
                .map_or("", |path| unquote(text(path, source)));
            let package = path.rsplit('/').next();
            match node.child_by_field_name("name").map(|n| text(n, source)) {
                Some(".") => vec![import(ImportKind::Glob, path, None, None)],
                Some("_") => vec![import(ImportKind::Effect, path, None, None)],
                alias => vec![import(ImportKind::Namespace, path, None, alias.or(package))],
            }
        }),
        CodeLanguage::Java => (node.kind() == "import_declaration").then(|| {
            let path = text(node, source)
                .trim_start_matches("import")
                .trim()
                .trim_start_matches("static ")
                .trim_end_matches(';')
                .trim();
            match path.rsplit_once('.') {
                Some((module, "*")) => vec![import(ImportKind::Glob, module, None, None)],
                Some((module, name)) => {
                    vec![import(ImportKind::Named, module, Some(name), Some(name))]
                }
                None => Vec::new(),
            }
        }),
        CodeLanguage::Cpp => (node.kind() == "preproc_include").then(|| {
            node.child_by_field_name("path")
                .map(|path| import(ImportKind::Effect, unquote(text(path, source)), None, None))
                .into_iter()
                .collect()
        }),
        CodeLanguage::Json => None,
    }
}

fn split_list(list: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, c) in list.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&list[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    parts
}

fn join(prefix: &str, rest: &str) -> String {
    if prefix.is_empty() || rest.is_empty() {
        format!("{prefix}{rest}")
    } else {
        format!("{prefix}::{rest}")
    }
}

fn use_tree(tree: &str, out: &mut Vec<Import>) {
    let mut pending = vec![(String::new(), tree)];
    while let Some((prefix, tree)) = pending.pop() {
        let tree = tree.trim();
        if tree.is_empty() {
            continue;
        }
        if let Some(open) = tree.find('{') {
            let path = tree[..open].trim().trim_end_matches("::");
            let end = tree.rfind('}').unwrap_or(tree.len()).max(open + 1);
            let prefix = join(&prefix, path);
            for part in split_list(&tree[open + 1..end]) {
                pending.push((prefix.clone(), part));
            }
            continue;
        }
        let (path, alias) = match tree.split_once(" as ") {
            Some((path, alias)) => (path.trim(), Some(alias.trim())),
            None => (tree, None),
        };
        let full = join(&prefix, path);
        let full = full.strip_suffix("::self").unwrap_or(&full);
        let (module, name) = full.rsplit_once("::").unwrap_or(("", full));
        out.push(if name == "*" {
            import(ImportKind::Glob, module, None, None)
        } else {
            import(
                ImportKind::Named,
                module,
                Some(name),
                Some(alias.unwrap_or(name)),
            )
        });
    }
}

fn rust(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    let mut out = Vec::new();
    match node.kind() {
        "use_declaration" => {
            let tree: Vec<&str> = text(node.child_by_field_name("argument")?, source)
                .lines()
                .map(|line| line.split("//").next().unwrap_or(""))
                .collect();
            use_tree(&tree.join(" "), &mut out);
        }
        "extern_crate_declaration" => {
            let name = text(node.child_by_field_name("name")?, source);
            let alias = node.child_by_field_name("alias").map(|n| text(n, source));
            out.push(import(
                ImportKind::Named,
                "",
                Some(name),
                Some(alias.unwrap_or(name)),
            ));
        }
        "mod_item" if node.child_by_field_name("body").is_none() => {
            let name = text(node.child_by_field_name("name")?, source);
            out.push(import(ImportKind::Named, "self", Some(name), Some(name)));
        }
        _ => return None,
    }
    let public = children(node)
        .iter()
        .any(|child| child.kind() == "visibility_modifier");
    for item in &mut out {
        item.reexported = public;
    }
    Some(out)
}

fn python(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    let from = match node.kind() {
        "import_statement" => None,
        "import_from_statement" => {
            Some(text(node.child_by_field_name("module_name")?, source).to_string())
        }
        "future_import_statement" => return Some(Vec::new()),
        _ => return None,
    };
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for item in node.children_by_field_name("name", &mut cursor) {
        let alias = item.child_by_field_name("alias").map(|n| text(n, source));
        let path = item
            .child_by_field_name("name")
            .map_or_else(|| text(item, source), |name| text(name, source));
        out.push(match &from {
            Some(module) => import(
                ImportKind::Named,
                module,
                Some(path),
                Some(alias.unwrap_or(path)),
            ),
            None => import(
                ImportKind::Namespace,
                path,
                None,
                alias.or_else(|| path.rsplit('.').next()),
            ),
        });
    }
    if let (Some(module), true) = (&from, out.is_empty()) {
        out.push(import(ImportKind::Glob, module, None, None));
    }
    for item in &mut out {
        item.reexported = true;
    }
    Some(out)
}

fn script(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    match node.kind() {
        "import_statement" => script_import(node, source),
        "export_statement" => script_reexport(node, source),
        "variable_declarator" => script_require(node, source),
        _ => None,
    }
}

fn script_import(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    let module = unquote(text(node.child_by_field_name("source")?, source));
    let mut out = Vec::new();
    let clause = children(node)
        .into_iter()
        .find(|child| child.kind() == "import_clause");
    for item in clause.map(children).unwrap_or_default() {
        match item.kind() {
            "identifier" => out.push(import(
                ImportKind::Named,
                module,
                Some("default"),
                Some(text(item, source)),
            )),
            "namespace_import" => out.push(import(
                ImportKind::Namespace,
                module,
                None,
                item.named_child(0).map(|name| text(name, source)),
            )),
            _ => out.extend(children(item).into_iter().filter_map(|specifier| {
                let name = text(specifier.child_by_field_name("name")?, source);
                let alias = specifier
                    .child_by_field_name("alias")
                    .map(|alias| text(alias, source));
                Some(import(
                    ImportKind::Named,
                    module,
                    Some(unquote(name)),
                    Some(alias.unwrap_or(name)),
                ))
            })),
        }
    }
    if out.is_empty() {
        out.push(import(ImportKind::Effect, module, None, None));
    }
    Some(out)
}

/// An export clause binds nothing locally. `local` holds the exported name instead.
fn script_reexport(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    let clause = children(node)
        .into_iter()
        .find(|child| child.kind() == "export_clause");
    let module = node
        .child_by_field_name("source")
        .map(|module| unquote(text(module, source)));
    if clause.is_none() && module.is_none() {
        return None;
    }
    let mut out: Vec<Import> = clause
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|specifier| {
            let name = text(specifier.child_by_field_name("name")?, source);
            let alias = specifier
                .child_by_field_name("alias")
                .map(|alias| text(alias, source));
            Some(import(
                ImportKind::Named,
                module.unwrap_or(""),
                Some(name),
                Some(alias.unwrap_or(name)),
            ))
        })
        .collect();
    if out.is_empty() {
        out.push(import(ImportKind::Glob, module?, None, None));
    }
    for item in &mut out {
        item.reexported = true;
    }
    Some(out)
}

fn script_require(node: Node<'_>, source: &str) -> Option<Vec<Import>> {
    let call = node.child_by_field_name("value")?;
    let function = call.child_by_field_name("function")?;
    if text(function, source) != "require" {
        return None;
    }
    let module = unquote(text(
        call.child_by_field_name("arguments")?.named_child(0)?,
        source,
    ));
    let target = node.child_by_field_name("name")?;
    if target.kind() == "identifier" {
        let local = Some(text(target, source));
        return Some(vec![
            import(ImportKind::Namespace, module, None, local),
            import(ImportKind::Named, module, Some("default"), local),
        ]);
    }
    let names = children(target).into_iter().filter_map(|item| {
        let (name, local) = match item.kind() {
            "shorthand_property_identifier_pattern" => (item, item),
            "pair_pattern" => (
                item.child_by_field_name("key")?,
                item.child_by_field_name("value")?,
            ),
            _ => return None,
        };
        Some(import(
            ImportKind::Named,
            module,
            Some(text(name, source)),
            Some(text(local, source)),
        ))
    });
    Some(names.collect())
}

/// The module of an `import("...")` or bare `require("...")` expression.
pub(super) fn dynamic_import(node: Node<'_>, source: &str) -> Option<Import> {
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    if function.kind() != "import" && text(function, source) != "require" {
        return None;
    }
    let argument = node.child_by_field_name("arguments")?.named_child(0)?;
    (argument.kind() == "string").then(|| {
        import(
            ImportKind::Dynamic,
            unquote(text(argument, source)),
            None,
            None,
        )
    })
}
