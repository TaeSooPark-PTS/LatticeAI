# Vendored crates

## wgpu-hal 27.0.4

The source of the crate as published on crates.io (MIT OR Apache-2.0, both licences are in its folder) with one added line in `src/metal/layer_observer.rs`:

```rust
let _: () = unsafe { msg_send![super(this, class!(CAMetalLayer)), dealloc] };
```

The published `dealloc` does not call the one of `CAMetalLayer`, so macOS keeps the pictures of every closed window, about 58 MB each time on a laptop screen. The examples, the lock file and the packaging files are left out.

`desktop/Cargo.toml` selects this copy under `[patch.crates-io]`. Remove it when iced uses a release of wgpu-hal that has the fix.
