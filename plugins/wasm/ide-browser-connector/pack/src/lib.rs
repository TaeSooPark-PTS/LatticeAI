//! Turns what browser and editor extensions report into checked facts about the open document:
//! where it comes from, which state it has, what its forms do, and where text would run as code.
//!
//! It needs no permission at all. It starts nothing and never hands on commands, contents of files
//! or values of fields.

pub mod form;
pub mod origin;
pub mod report;

use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};

/// The pack.
#[derive(Debug, Default)]
pub struct IdeBrowserConnector;

export_pack!(IdeBrowserConnector);

impl Pack for IdeBrowserConnector {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "browser" => Outcome::of(&report::browser(&input(request)?)),
            "editor" => Outcome::of(&report::editor(&input(request)?)),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
