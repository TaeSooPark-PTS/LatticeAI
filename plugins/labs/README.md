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
| `federated-query` | 16.1 | Attacks on the answers do no better than the budget allows, and cannot rebuild a table | Met: with a whole budget of 1.0, a person is guessed right in 72.9% of cases (limit 73.1%, chance 50%), and 200 to 500 answers rebuild 49% to 54% of secret bits (`tests/attacks.rs`) |
| `homelab-interlock` | 16.1 | No command leaves without an emergency stop of its own | Met in simulation: a bridged contact, a stop that leaves the machine running and a dead relay each keep commands off (`pack/tests/plant.rs`). Not tried on a real relay |
