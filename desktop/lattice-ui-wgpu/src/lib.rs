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

#[cfg(test)]
mod tests {
    /// Cargo only warns when a newer version leaves a patch unused, and then every closed window
    /// keeps its Metal layer again. `vendor/README.md` tells what to do.
    #[test]
    fn the_patched_graphics_library_is_the_one_in_use() {
        let lock = include_str!("../../Cargo.lock").replace('\r', "");
        let packages = lock.split("[[package]]\n");
        let used: Vec<&str> = packages
            .filter(|package| package.starts_with("name = \"wgpu-hal\"\n"))
            .collect();
        assert_eq!(used.len(), 1, "one version: {used:?}");
        assert!(!used[0].contains("\nsource = "), "not the patched one");
    }
}
