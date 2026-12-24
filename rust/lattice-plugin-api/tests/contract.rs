//! The copied contract must stay the one that packs are built against.

use std::path::Path;

#[test]
fn the_contract_is_the_one_of_the_plugins_workspace() -> std::io::Result<()> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = here.join("../../plugins/protocol");
    if !source.exists() {
        return Ok(());
    }
    for file in [
        "src/types.rs",
        "src/host.rs",
        "src/manifest.rs",
        "src/schema.rs",
        "src/wire.rs",
        "wit/plugin.wit",
        "schema/pack.schema.json",
    ] {
        assert!(
            std::fs::read(source.join(file))? == std::fs::read(here.join(file))?,
            "copy plugins/protocol/{file} to rust/lattice-plugin-api"
        );
    }
    Ok(())
}
