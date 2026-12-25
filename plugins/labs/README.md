# Experimental packs

A pack in this folder has `"labs": true` in its `pack.json`. Its idea is not proven yet, so each one
has a target that can be measured. Until the target is met:

- `scripts/build_native.mjs` leaves it out of the application. `LATTICE_PACKS_LABS=1` puts all of
  them in, and `LATTICE_PACKS=<id>` puts in only the ones it names.
- The application marks it as experimental, and says so again before it is turned on. Like every
  pack it stays off until an owner installs it and agrees to its rights.
- While it is off it uses nothing: no process, no thread, no connection, no model.

A pack that has not met its target after two minor releases in a row is removed. One that has met it
moves to `wasm/` or `native/` and loses the `labs` field.

To make one, run `cargo pack new wasm|native <id>`, move the folder here and set the field.

| Pack | Since | Target | Measured |
| --- | --- | --- | --- |
| `training-dataset` | 16.1 | A text without a complete origin is never put into a version | Met: 13 kinds of gap or change each stop the whole version (`src/tests.rs`, `pack/src/tests.rs`) |
| `geo-contour` | 16.1 | No crossing is left between the lines of a map | Met on 24 made-up scans, 1,476 lines: 0 left (`src/tests.rs` also untangles 60 random tangles). 145 of 160 written heights read, none wrong was used. Heights marked as certain were right in 145 of 145 lines; assumed ones in about half |
