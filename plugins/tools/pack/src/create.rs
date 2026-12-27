//! Creates a pack that builds and passes its first case.

use std::path::{Path, PathBuf};

use protocol::manifest::{is_pack_id, PackKind};

use crate::workspace::{kind_folder, FOLDERS};
use crate::Result;

const LIB: &str = include_str!("../templates/lib.rs.txt");
const MAIN: &str = include_str!("../templates/main.rs.txt");
const CASE: &str = include_str!("../templates/case.json.txt");
const MANIFEST: &str = include_str!("../templates/pack.json.txt");
const CARGO: &str = include_str!("../templates/Cargo.toml.txt");

/// Writes the files of a new pack and returns its folder.
///
/// When a library is there already, the pack becomes a thin crate in its `pack` folder that
/// depends on it.
pub fn create(root: &Path, kind: PackKind, id: &str) -> Result<PathBuf> {
    if !is_pack_id(id) {
        return Err(format!(
            "`{id}` must be lowercase letters and digits, joined by single hyphens"
        ));
    }
    for folder in FOLDERS {
        if root.join(folder).join(id).join("pack").exists() {
            return Err(format!("there is a pack `{id}` already"));
        }
    }
    let library_folder = root.join(kind_folder(kind)).join(id);
    let adopted = adopt(&library_folder)?;
    let folder = library_folder.join("pack");
    let type_name: String = id
        .split('-')
        .flat_map(|part| {
            let mut letters = part.chars();
            letters
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(letters)
        })
        .collect();
    let (kind_line, library, export, export_name) = match kind {
        PackKind::Wasm => (
            "\"kind\": \"wasm\"",
            "[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n\n",
            format!("export_pack!({type_name});\n\n"),
            "export_pack, ",
        ),
        PackKind::Native => (
            "\"kind\": \"native\",\n  \"pool\": \"data\"",
            "",
            String::new(),
            "",
        ),
    };
    let fill = |template: &str| {
        template
            .replace("{{id}}", id)
            .replace("{{crate}}", &id.replace('-', "_"))
            .replace("{{type}}", &type_name)
            .replace("{{kind}}", kind_line)
            .replace("{{library}}", library)
            .replace("{{adopted}}", &adopted)
            .replace("{{export}}", &export)
            .replace("[[export_name]]", export_name)
    };
    let mut files = vec![
        ("Cargo.toml", CARGO),
        ("pack.json", MANIFEST),
        ("src/lib.rs", LIB),
        ("cases/first.json", CASE),
    ];
    if kind == PackKind::Native {
        files.push(("src/main.rs", MAIN));
    }
    for (name, template) in files {
        let path = folder.join(name);
        let parent = path.parent().unwrap_or(&folder);
        std::fs::create_dir_all(parent)
            .and_then(|()| std::fs::write(&path, fill(template)))
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    let manifest = root.join("Cargo.toml");
    let problem = |error: std::io::Error| format!("{}: {error}", manifest.display());
    let text = std::fs::read_to_string(&manifest).map_err(problem)?;
    let joined = with_member(&text, &format!("{}/{id}/pack", kind_folder(kind)))
        .ok_or_else(|| format!("{}: there is no list of members", manifest.display()))?;
    std::fs::write(&manifest, joined).map_err(problem)?;
    Ok(folder)
}

/// Adds a member at the end of the list in the manifest of the workspace.
fn with_member(text: &str, member: &str) -> Option<String> {
    let start = text.find("members = [\n")?;
    let end = start + text[start..].find("\n]")? + 1;
    Some(format!(
        "{}    \"{member}\",\n{}",
        &text[..end],
        &text[end..]
    ))
}

/// Takes a library that stood alone into this workspace, and answers the dependency line for it.
///
/// A library written on its own has an empty `[workspace]` table, which cargo does not accept
/// inside another workspace. That table is the only thing that changes.
fn adopt(folder: &Path) -> Result<String> {
    let path = folder.join("Cargo.toml");
    if !path.exists() {
        return Ok(String::new());
    }
    let problem = |error: std::io::Error| format!("{}: {error}", path.display());
    let text = std::fs::read_to_string(&path).map_err(problem)?;
    let name = text
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "name").then(|| value.trim().trim_matches('"').to_string())
        })
        .ok_or_else(|| format!("{}: the package has no name", path.display()))?;
    let alone = without_empty_workspace(&text)
        .map_err(|message| format!("{}: {message}", path.display()))?;
    if alone != text {
        std::fs::write(&path, alone).map_err(problem)?;
    }
    Ok(format!("{name} = {{ path = \"..\" }}\n"))
}

fn without_empty_workspace(text: &str) -> Result<String> {
    let mut kept = String::with_capacity(text.len());
    let mut inside = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[workspace]";
            if inside {
                continue;
            }
        }
        if inside && !trimmed.is_empty() && !trimmed.starts_with('#') {
            return Err(format!("move `{trimmed}` out of [workspace] first"));
        }
        if !inside {
            kept.push_str(line);
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pack_joins_the_list_of_the_workspace() {
        let text = "[workspace]\nmembers = [\n    \"sdk\",\n]\n\n[profile.wasm]\nstrip = true\n";
        assert_eq!(
            with_member(text, "wasm/a/pack").as_deref(),
            Some("[workspace]\nmembers = [\n    \"sdk\",\n    \"wasm/a/pack\",\n]\n\n[profile.wasm]\nstrip = true\n")
        );
        assert_eq!(with_member("[workspace]\n", "wasm/a/pack"), None);
    }

    #[test]
    fn only_an_empty_workspace_table_is_removed() {
        let text = "[package]\nname = \"a\"\n\n[workspace]\n\n[dependencies]\nserde = \"1\"\n";
        assert_eq!(
            without_empty_workspace(text).as_deref(),
            Ok("[package]\nname = \"a\"\n\n[dependencies]\nserde = \"1\"\n")
        );
        assert!(without_empty_workspace("[workspace]\nmembers = [\"x\"]\n").is_err());
        assert_eq!(
            without_empty_workspace("[package]\n").as_deref(),
            Ok("[package]\n")
        );
    }
}
