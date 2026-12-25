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
| `ambient-proactive` | 16.1 | At least 30% of the cards are opened within 30 days of real use | Not measured yet: the pack counts for 30 days and 20 cards before it answers (`acceptance`). Proven in tests: no card during concentrated work, and at most two within any hour |
| `hand-gesture-cmd` | 16.1 | People with reduced mobility or hearing try it for real and can use it | Not measured yet, and not tried with a real camera. Only drawn hands in three skin tones were recognised (`src/tests.rs`) |
