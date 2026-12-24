//! Generated from `plugin.wit`.

wasmtime::component::bindgen!({
    path: "../lattice-plugin-api/wit",
    world: "plugin",
    imports: { default: trappable },
    with: {
        "lattice:plugin/host.blob": crate::bridge::BlobHandle,
        "lattice:plugin/host.graph": crate::bridge::GraphHandle,
        "lattice:plugin/host.documents": crate::bridge::DocumentsHandle,
        "lattice:plugin/host.http": crate::bridge::HttpHandle,
        "lattice:plugin/host.store": crate::bridge::StoreHandle,
        "lattice:plugin/host.model": crate::bridge::ModelHandle,
        "lattice:plugin/host.context": crate::bridge::ContextHandle,
    },
});
