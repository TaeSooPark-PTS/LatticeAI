//! The knowledge graph as a cloud of spheres around the model of the brain.

mod camera;
mod flat;
mod gpu;
mod model;
mod scene;
mod view;

pub use camera::Camera;
pub use model::{Broken, Model};
pub use scene::{Node, Scene};
pub use view::{graph, Painter};
