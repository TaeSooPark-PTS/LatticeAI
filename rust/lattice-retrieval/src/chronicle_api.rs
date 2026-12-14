pub mod json;
use lattice_search::state::pytime;
pub mod routes;
pub mod service;
pub mod store;

pub use routes::{router, MOUNTED};
