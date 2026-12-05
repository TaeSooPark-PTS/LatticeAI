use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use quote::ToTokens;
use sha2::{Digest, Sha256};
use syn::visit::{self, Visit};
use syn::visit_mut::{self, VisitMut};
use syn::{Block, ImplItemFn, ItemFn, PathArguments, TraitItemFn};

const USAGE: &str = "usage: cargo xtask move-proof BASE [--map old::module=new::module] [--allow exceptions.json] -- PATH...";
type Counts = BTreeMap<String, usize>;

struct Mapping {
    from: syn::Path,
    to: syn::Path,
}

fn module_path(s: &str) -> Result<syn::Path, String> {
    syn::parse_str::<syn::Path>(s)
        .ok()
        .filter(|path| {
            path.leading_colon.is_none() && path.segments.iter().all(|s| s.arguments.is_none())
        })
        .ok_or_else(|| format!("invalid module path {s}"))
}

impl Mapping {
    fn parse(s: &str) -> Result<Self, String> {
        let (from, to) = s.split_once('=').ok_or(USAGE)?;
        Ok(Self {
            from: module_path(from)?,
            to: module_path(to)?,
        })
    }
}

struct Normalize<'a>(&'a [Mapping]);

impl VisitMut for Normalize<'_> {
    fn visit_path_mut(&mut self, path: &mut syn::Path) {
        visit_mut::visit_path_mut(self, path);
        if path.leading_colon.is_some() {
            return;
        }
        for mapping in self.0 {
            let len = mapping.from.segments.len();
            if path.segments.len() < len {
                continue;
            }
            if mapping
                .from
                .segments
                .iter()
                .zip(&path.segments)
                .all(|(a, b)| a.ident == b.ident && matches!(b.arguments, PathArguments::None))
            {
                let tail = path.segments.iter().skip(len).cloned();
                path.segments = mapping.to.segments.iter().cloned().chain(tail).collect();
                break;
            }
        }
    }
}

struct Bodies<'a> {
    counts: &'a mut Counts,
    maps: &'a [Mapping],
}

impl Bodies<'_> {
    fn add(&mut self, name: &syn::Ident, block: &Block) {
        let mut block = block.clone();
        Normalize(self.maps).visit_block_mut(&mut block);
        let digest = Sha256::digest(block.into_token_stream().to_string().as_bytes());
        let mut hash = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = std::fmt::Write::write_fmt(&mut hash, format_args!("{byte:02x}"));
        }
        *self.counts.entry(format!("{name} {hash}")).or_default() += 1;
    }

    fn read(&mut self, path: &str, source: &str) -> Result<(), String> {
        let file = syn::parse_file(source).map_err(|e| format!("{path}: {e}"))?;
        self.visit_file(&file);
        Ok(())
    }
}

impl<'ast> Visit<'ast> for Bodies<'_> {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        self.add(&item.sig.ident, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        self.add(&item.sig.ident, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast TraitItemFn) {
        if let Some(body) = &item.default {
            self.add(&item.sig.ident, body);
            visit::visit_block(self, body);
        }
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

fn paths(root: &Path, cmd: &[&str], scope: &[String]) -> Result<BTreeSet<String>, String> {
    let args: Vec<_> = cmd
        .iter()
        .copied()
        .chain(scope.iter().map(String::as_str))
        .collect();
    Ok(git(root, &args)?
        .split_terminator('\0')
        .filter(|p| p.ends_with(".rs"))
        .map(str::to_owned)
        .collect())
}

fn differences(before: &Counts, after: &Counts) -> BTreeSet<String> {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let old = before.get(key).copied().unwrap_or(0);
            let new = after.get(key).copied().unwrap_or(0);
            (old != new).then(|| format!("{old}->{new} {key}"))
        })
        .collect()
}

fn exceptions(path: &Path) -> Result<BTreeSet<String>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reasons: BTreeMap<String, String> =
        serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if reasons.values().any(|reason| reason.trim().is_empty()) {
        return Err("every move-proof exception needs a reason".into());
    }
    Ok(reasons.into_keys().collect())
}

pub fn run(root: &Path, args: &[String]) -> Result<(), String> {
    let base = args.first().ok_or(USAGE)?;
    let split = args.iter().position(|arg| arg == "--").ok_or(USAGE)?;
    if split == 0 || split + 1 == args.len() {
        return Err(USAGE.into());
    }
    let mut maps = Vec::new();
    let mut allowed = BTreeSet::new();
    for option in args[1..split].chunks(2) {
        match option {
            [key, value] if key == "--map" => maps.push(Mapping::parse(value)?),
            [key, value] if key == "--allow" => allowed.extend(exceptions(&root.join(value))?),
            _ => return Err(USAGE.into()),
        }
    }
    let scope = &args[split + 1..];
    let commit = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    let base = commit.trim();
    let old_files = paths(root, &["ls-tree", "-rz", "--name-only", base, "--"], scope)?;
    let new_files = paths(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ],
        scope,
    )?;
    let mut before = Counts::new();
    let mut after = Counts::new();
    for path in &old_files {
        let source = git(root, &["show", &format!("{base}:{path}")])?;
        Bodies {
            counts: &mut before,
            maps: &maps,
        }
        .read(path, &source)?;
    }
    for path in new_files {
        let abs = root.join(&path);
        match fs::symlink_metadata(&abs) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(format!("{path} is not a regular Rust source file")),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{path}: {e}")),
        }
        let source = fs::read_to_string(abs).map_err(|e| format!("{path}: {e}"))?;
        Bodies {
            counts: &mut after,
            maps: &maps,
        }
        .read(&path, &source)?;
    }
    if before.is_empty() || after.is_empty() {
        return Err("move-proof needs Rust function bodies in both trees".into());
    }
    let changes = differences(&before, &after);
    if changes != allowed {
        for line in changes.difference(&allowed) {
            eprintln!("unexpected {line}");
        }
        for line in allowed.difference(&changes) {
            eprintln!("unused exception {line}");
        }
        return Err("function multiplicities differ from the reviewed changes".into());
    }
    println!(
        "move-proof: {} before, {} after, {} reviewed differences",
        before.values().sum::<usize>(),
        after.values().sum::<usize>(),
        changes.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(text: &str) -> Counts {
        let mut counts = Counts::new();
        Bodies {
            counts: &mut counts,
            maps: &[Mapping::parse("crate::old=crate::new").unwrap()],
        }
        .read("fixture.rs", text)
        .unwrap();
        counts
    }

    #[test]
    fn paths_and_spacing_normalize_but_literals_and_calls_do_not() {
        let before = collect("fn f(){crate::old::g(1);}");
        assert_eq!(
            before,
            collect("mod moved { fn f() { crate::new::g(1); } }")
        );
        assert_ne!(before, collect("fn f(){crate::old::h(1);}"));
        assert_ne!(
            collect("fn f(){g(\"crate::old\");}"),
            collect("fn f(){g(\"crate::new\");}")
        );
    }

    #[test]
    fn a_mapping_can_name_a_reexported_item_exactly() {
        let item = |text: &str| {
            let mut counts = Counts::new();
            Bodies {
                counts: &mut counts,
                maps: &[Mapping::parse("core::f=base::redact::f").unwrap()],
            }
            .read("fixture.rs", text)
            .unwrap();
            counts
        };
        assert_eq!(
            item("fn g(){core::f(1);}"),
            item("fn g(){base::redact::f(1);}")
        );
        assert_ne!(
            item("fn g(){core::fx(1);}"),
            item("fn g(){base::redact::fx(1);}")
        );
    }

    #[test]
    fn copies_missing_methods_and_changed_trait_defaults_are_detected() {
        let before = collect("struct T; impl T {fn f(){a()}} trait P {fn g(){b()} fn h();}");
        let after = collect(
            "struct T; impl T {fn f(){a()}} mod x {fn f(){a()}} trait P {fn g(){c()} fn h();}",
        );
        assert_eq!(differences(&before, &after).len(), 3);
        assert_eq!(differences(&before, &Counts::new()).len(), 2);
    }
}
