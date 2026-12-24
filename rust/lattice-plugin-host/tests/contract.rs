//! The copied bridge must stay the one that packs are developed against.

use std::path::Path;

#[test]
fn the_bridge_is_the_one_of_the_pack_tool() -> std::io::Result<()> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tool = here.join("../../plugins/tools/pack/src/bridge.rs");
    if tool.exists() {
        assert!(
            std::fs::read(tool)? == std::fs::read(here.join("src/bridge.rs"))?,
            "copy plugins/tools/pack/src/bridge.rs to rust/lattice-plugin-host/src"
        );
    }
    Ok(())
}
