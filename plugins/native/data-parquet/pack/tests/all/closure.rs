//! The application itself must not contain the engines of the data packs.

use std::path::Path;

#[test]
fn the_host_links_neither_arrow_nor_duckdb() -> std::io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../rust/Cargo.lock");
    let lock = std::fs::read_to_string(root)?;
    let found: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| {
            matches!(*name, "arrow" | "parquet" | "duckdb" | "libduckdb-sys")
                || name.starts_with("arrow-")
        })
        .collect();
    assert!(
        lock.contains("name = \"serde\""),
        "the lock file was not read"
    );
    assert_eq!(found, Vec::<&str>::new());
    Ok(())
}
