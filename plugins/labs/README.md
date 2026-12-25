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
| `point-cloud` | 16.1 | A 12-million-point cloud opens and turns inside the memory limits, and people use it for 30 days | Memory met: 12 million points are sorted in 5.5 s inside 256 MiB, and the screen holds at most 3 million points (about 60 MiB, no graphics memory). A 960 by 540 picture of a million points takes 0.05 to 0.1 s. Use over 30 days is not measured yet |
| `cad-step` | 16.1 | A STEP file that is read and written again keeps its shape exactly | Met on 34 files that OpenCASCADE wrote (mm, inch and metre; AP203, AP214 and AP242): the model read again is equal bit by bit, and OpenCASCADE measures the same volume and area within 1e-12. 557 of 620 random designs were built with the volume that their features give, and 63 were refused because their pieces touch only along a line or in a point. The pack is written in Rust and does not run OpenCASCADE: roundings of edges in space, cuts between parts and assemblies are missing |
| `music-omr` | 16.1 | Notes are read with a pitch F1 of at least 0.95 on a public benchmark | Not measured on a public benchmark yet. On 48 pages that were drawn from scores the network had never seen (8,502 notes), pitch F1 is 0.995 and start of the note 0.991. After the same pages were bent, tilted and blurred it is 0.995 and 0.983. These are drawings, not real scans or handwriting. A full page takes up to 15 s, so one run reads at most 3 pages |
