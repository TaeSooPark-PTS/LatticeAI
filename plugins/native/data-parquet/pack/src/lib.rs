//! Looks into Parquet, Arrow, CSV and JSON files, answers questions about them and converts them.
//!
//! A question reads only the columns, row groups and pages that it needs. Files that the
//! application placed in the sandbox are used where they are, without a copy.

use lattice_pack_sdk::{input, Blob, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Serialize;

pub mod convert;
pub mod inspect;
pub mod query;

#[derive(Default)]
pub struct DataParquet;

impl Pack for DataParquet {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "inspect" => inspect::inspect(host, file(request)?, &input(request)?),
            "query" => query::query(host, file(request)?, &input(request)?),
            "convert" => convert::convert(host, &request.blobs, &input(request)?),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}

fn file(request: &Request) -> PackResult<&Blob> {
    request
        .blobs
        .first()
        .ok_or_else(|| PackError::invalid("there is no file").at("/files"))
}

/// The input file that an answer rests on.
#[derive(Debug, Serialize)]
pub struct Origin<'a> {
    pub file: &'a str,
    pub sha256: &'a str,
}

impl<'a> From<&'a Blob> for Origin<'a> {
    fn from(blob: &'a Blob) -> Self {
        Self {
            file: &blob.name,
            sha256: &blob.sha256,
        }
    }
}
