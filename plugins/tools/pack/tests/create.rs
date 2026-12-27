//! A new pack works at once, and an existing library becomes one without a change to its code.

use std::path::{Path, PathBuf};
use std::process::Command;

use lattice_pack_tool::create::create;
use lattice_pack_tool::workspace::{packs, select};
use protocol::manifest::PackKind;

type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A workspace of its own with the contract, the SDK and one pack of each kind.
fn workspace(name: &str) -> Checked<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = std::env::temp_dir().join(format!("lattice-create-{name}-{}", std::process::id()));
    for part in ["protocol", "sdk"] {
        copy(&source.join(part), &root.join(part))?;
    }
    let manifest: String = std::fs::read_to_string(source.join("Cargo.toml"))?
        .split_inclusive('\n')
        .filter(|line| {
            let member = line.starts_with("    \"") && line.ends_with("\",\n");
            !member || line.contains("\"protocol\"") || line.contains("\"sdk\"")
        })
        .filter(|line| !line.starts_with("lattice-pack-tool = "))
        .collect();
    std::fs::write(root.join("Cargo.toml"), manifest)?;
    std::fs::copy(source.join("Cargo.lock"), root.join("Cargo.lock"))?;
    create(&root, PackKind::Wasm, "first-try")?;
    create(&root, PackKind::Native, "second-try")?;
    Ok(root)
}

fn cargo(folder: &Path, arguments: &[&str]) -> Checked {
    let output = Command::new(env!("CARGO"))
        .current_dir(folder)
        .args(arguments)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).into_owned().into())
}

#[test]
fn new_packs_of_both_kinds_pass() -> Checked {
    let root = workspace("new")?;
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
    for member in ["wasm/first-try/pack", "native/second-try/pack"] {
        assert!(manifest.contains(&format!("    \"{member}\",\n")));
    }
    assert!(create(&root, PackKind::Wasm, "second-try").is_err());
    assert!(create(&root, PackKind::Wasm, "Bad_Name").is_err());
    cargo(
        &root,
        &[
            "test",
            "--quiet",
            "-p",
            "first-try-pack",
            "-p",
            "second-try-pack",
        ],
    )?;
    for pack in packs(&root)? {
        assert_eq!(lattice_pack_tool::check::check(&root, &pack), Ok(1));
    }
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn an_experiment_lives_among_the_experiments_only() -> Checked {
    let root = std::env::temp_dir().join(format!("lattice-labs-{}", std::process::id()));
    for name in ["wasm", "native", "labs"] {
        std::fs::create_dir_all(root.join(name))?;
    }
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\n    \"sdk\",\n]\n",
    )?;
    create(&root, PackKind::Wasm, "first-try")?;
    let path = root.join("wasm/first-try/pack/pack.json");
    let manifest = std::fs::read_to_string(&path)?;
    std::fs::write(&path, manifest.replacen('{', "{ \"labs\": true,", 1))?;
    assert!(packs(&root).is_err_and(|error| error.contains("belongs in `labs/`")));
    std::fs::rename(root.join("wasm/first-try"), root.join("labs/first-try"))?;
    let found = packs(&root)?;
    assert!(found.len() == 1 && found[0].manifest.labs);
    assert!(create(&root, PackKind::Wasm, "first-try").is_err());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn a_library_that_stood_alone_becomes_a_pack() -> Checked {
    let root = workspace("adopt")?;
    let library = root.join("wasm/loner");
    std::fs::create_dir_all(library.join("src"))?;
    std::fs::write(
        library.join("Cargo.toml"),
        "[package]\nname = \"loner\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )?;
    let code = "pub fn answer() -> u32 {\n    42\n}\n\n#[test]\nfn answers() {\n    assert_eq!(answer(), 42);\n}\n";
    std::fs::write(library.join("src/lib.rs"), code)?;

    cargo(&root, &["metadata", "--format-version", "1"])?;
    cargo(&library, &["test", "--quiet"])?;
    assert_eq!(packs(&root)?.len(), 2);

    let folder = create(&root, PackKind::Wasm, "loner")?;
    let source = folder.join("src/lib.rs");
    let adapter = std::fs::read_to_string(&source)?.replace(
        "format!(\"Hello, {name}!\")",
        "format!(\"Hello, {name}! {}\", loner::answer())",
    );
    std::fs::write(&source, adapter.replace("Hello, Mina!", "Hello, Mina! 42"))?;
    let case = folder.join("cases/first.json");
    let expected = std::fs::read_to_string(&case)?.replace("Mina!", "Mina! 42");
    std::fs::write(&case, expected)?;

    cargo(
        &root,
        &["test", "--quiet", "-p", "loner-pack", "-p", "loner"],
    )?;
    cargo(&library, &["test", "--quiet"])?;
    let pack = select(&root, &["loner".to_string()])?.remove(0);
    assert_eq!(lattice_pack_tool::check::check(&root, &pack), Ok(1));
    assert_eq!(std::fs::read_to_string(library.join("src/lib.rs"))?, code);
    std::fs::remove_dir_all(root)?;
    Ok(())
}
