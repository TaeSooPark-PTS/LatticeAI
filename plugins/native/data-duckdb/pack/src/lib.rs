//! SQL and pivot tables over Arrow tables, in a DuckDB that cannot reach anything else.
//!
//! The database lives in memory. It has no access to files, the network or extensions, its
//! settings are locked, and it runs one `SELECT` at a time. Tables enter as Arrow IPC inputs of
//! the action and stay loaded while the process lives, so that a following query on the same
//! tables starts at once.

use lattice_pack_sdk::{input, Host, Outcome, Pack, PackError, PackResult, Request};

pub mod drill;
pub mod engine;
pub mod failure;
pub mod guard;
pub mod load;
pub mod pivot;
pub mod plan;
pub mod query;
pub mod run;

use engine::Session;

#[derive(Default)]
pub struct Duckdb {
    session: Option<Session>,
}

impl Pack for Duckdb {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "tables" => {
                let wanted: query::TablesInput = input(request)?;
                query::tables(host, self.session(host, request, &wanted.names)?, &wanted)
            }
            "query" => {
                let wanted: query::QueryInput = input(request)?;
                query::query(host, self.session(host, request, &wanted.names)?, wanted)
            }
            "explain" => {
                let wanted: query::ExplainInput = input(request)?;
                query::explain(host, self.session(host, request, &wanted.names)?, wanted)
            }
            "pivot" => {
                let wanted: pivot::PivotInput = input(request)?;
                pivot::pivot(host, self.session(host, request, &wanted.names)?, &wanted)
            }
            "drill" => {
                let wanted: drill::DrillInput = input(request)?;
                drill::drill(host, self.session(host, request, &wanted.names)?, &wanted)
            }
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}

impl Duckdb {
    /// The database with the tables of this request. It is kept when the last request had the
    /// same tables, and made again otherwise.
    fn session(
        &mut self,
        host: &dyn Host,
        request: &Request,
        names: &[String],
    ) -> PackResult<&mut Session> {
        let wanted = load::wanted(request, names)?;
        let kept = self
            .session
            .take()
            .filter(|session| session.holds(&wanted, request.utc_offset_minutes));
        let session = match kept {
            Some(session) => session,
            None => Session::open(host, request, wanted)?,
        };
        Ok(self.session.insert(session))
    }
}
