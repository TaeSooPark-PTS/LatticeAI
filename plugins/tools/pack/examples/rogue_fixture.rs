//! Writes the rogue pack where the tests of `rust/lattice-plugin-host` expect it.
//!
//! Run `cargo run -p lattice-pack-tool --example rogue_fixture` after a change to the rogue pack
//! or to `plugin.wit`.

use std::path::Path;

use lattice_pack_tool::build::entry;
use lattice_pack_tool::workspace::load;
use protocol::manifest::PackKind;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = root.join("tools/rogue/pack");
    let pack = load(&source, PackKind::Wasm)?;
    let fixtures = root.join("../rust/lattice-plugin-host/tests/fixtures");
    std::fs::write(fixtures.join("rogue.wasm"), entry(&root, &pack, None)?)?;
    std::fs::copy(source.join("pack.json"), fixtures.join("rogue.json"))?;
    Ok(())
}
