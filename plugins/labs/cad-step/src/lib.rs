//! Bodies built from features, and STEP files that keep their shape exactly.

pub mod assembly;
pub mod carve;
pub mod check;
pub mod export;
pub mod formula;
pub mod import;
pub mod mesh;
pub mod part21;
pub mod plane;
pub mod solid;
pub mod spline;
pub mod stacked;
pub mod tree;
pub mod turned;

#[cfg(test)]
mod tests;
