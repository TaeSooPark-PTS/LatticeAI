//! Columnar input and output that the data packs share.
//!
//! [`source`] reads an input file in ranges, without copying it when the application placed it in
//! the sandbox. [`ipc`] turns Arrow IPC into record batches, [`value`] and [`schema`] turn them
//! into JSON, and [`sink`] keeps results in memory until they are large enough for a file.

#[cfg(feature = "files")]
pub mod aggregate;
#[cfg(feature = "files")]
pub mod convert;
#[cfg(feature = "files")]
pub mod csv_file;
pub mod error;
pub mod filter;
pub mod ipc;
#[cfg(feature = "files")]
pub mod jsonl_file;
#[cfg(feature = "files")]
pub mod order;
#[cfg(feature = "files")]
pub mod parquet_file;
pub mod schema;
pub mod sink;
pub mod source;
#[cfg(feature = "files")]
pub mod table;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "files")]
pub mod text;
pub mod value;
pub mod write;

pub use error::fail;
pub use ipc::IpcReader;
pub use sink::Sink;
pub use source::Source;
