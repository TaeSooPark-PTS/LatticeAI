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
| `mobile-companion` | 16.1 | At least 70% of the phone's code is the application's own web code | Met: 100%, no native phone code (`scripts/smoke_nearby.mjs mobile-companion`) |
| `webxr-spatial` | 16.1 | People find things in the graph faster and with fewer errors than on the flat view | Not measured: that needs people with a headset. The pack times both views on the same tasks |
| `local-lora` | 16.1 | An adapter wins at least 10 points on its own questions, loses at most 2 on general ones and gives no marker away | Not met reliably on Qwen2.5-0.5B with 60 steps on Korean film reviews: it wins 32 to 35 points and gives away 0 of 4 markers, but loses 2.0 points on 150 general questions and 4.0 on 300 others, so the trial refuses it. Gentler teaching (40 steps, a lower rate) still wins 31 points and still loses 3.0. A tiny model made for the tests wins 47.5 points, loses none and gives away 0 of 4 markers; one taught too long is stopped (`pack/tests/adapters.rs`) |
| `speculative-next` | 16.1 | A tree of guesses is at least 1.2 times as fast as a single line of them, and saves energy by a tenth on battery | Not met with two tiny models made for the tests: 1.01 times, and no guesses at all are faster still. Then the pack answers without them. Not measured on real models, and no energy meter was at hand (`pack/examples/compare.rs`) |
| `layer-sharding` | 16.1 | Two computers are at least 1.5 times as fast as one | Met in simulation for several questions at once: 1.9 times for eight, with two cores for each computer and 1 ms between them. One question alone gets no faster, and then the pack uses one computer. Not tried on two real computers (`pack/examples/two.rs`) |
| `hetero-scheduler` | 16.1 | At least 1.3 times as many words for each joule as the best single processor | Not measured: that needs a graphics processor and an energy meter. The answers are the same for every way to share the layers (`pack/tests/share.rs`). Neural processors are not used yet |
| `audio-stem` | 16.1 | A public song collection gives a good ratio of sound to error (SDR), within 16 GiB of memory | Memory met: 1.6 GiB for a song of four minutes with networks of the largest public size. On every fourth song of the MUSDB18 test part (13 songs) with the public Open-Unmix weights, the median SDR is 4.9 dB for vocals, 6.2 for drums, 3.1 for bass and 4.4 for the rest, with at most 1.2 GiB. The weights have 6.3, 5.7, 5.2 and 4.0 on all 50 songs. The parts are those of the original code to within 0.00002, and a test made of made-up songs gains 9 to 24 dB (`pack/tests/parts.rs`) |
| `video-matte` | 16.1 | A public tracking collection and a public matting collection both give good figures, within 16 GiB of memory | Memory met: 0.5 GiB at 1920x1080, at about 1.3 frames a second on four processor cores. Not met on DAVIS 2016: 20 clips marked on their first frame give an overlap of 54 % and an outline of 51 %, and fast or turning subjects are lost (`bmx-trees` 11 %, `cows` 87 %). Edges on 100 still portraits of PPM-100 with a given mask are off by 0.0058 on average, no better than the mask itself (0.0045). A public collection of videos with true edges was not measured. On six made-up clips of 60 frames, marked once, the overlap is 87 to 98 % (mean 94 %); it is weakest where the subject looks like its background or turns. Counting is checked against the evaluation program of the DAVIS contest, and edges against PyMatting (`pack/tests/matte.rs`) |
| `ambient-proactive` | 16.1 | At least 30% of the cards are opened within 30 days of real use | Not measured yet: the pack counts for 30 days and 20 cards before it answers (`acceptance`). Proven in tests: no card during concentrated work, and at most two within any hour |
| `hand-gesture-cmd` | 16.1 | People with reduced mobility or hearing try it for real and can use it | Not measured yet, and not tried with a real camera. Only drawn hands in three skin tones were recognised (`src/tests.rs`) |
| `geo-contour` | 16.1 | No crossing is left between the lines of a map | Met on 24 made-up scans, 1,476 lines: 0 left (`src/tests.rs` also untangles 60 random tangles). 145 of 160 written heights read, none wrong was used. Heights marked as certain were right in 145 of 145 lines; assumed ones in about half |
| `point-cloud` | 16.1 | A 12-million-point cloud opens and turns inside the memory limits, and people use it for 30 days | Memory met: 12 million points are sorted in 5.5 s inside 256 MiB, and the screen holds at most 3 million points (about 60 MiB, no graphics memory). A 960 by 540 picture of a million points takes 0.05 to 0.1 s. Use over 30 days is not measured yet |
| `cad-step` | 16.1 | A STEP file that is read and written again keeps its shape exactly | Met on 34 files that OpenCASCADE wrote (mm, inch and metre; AP203, AP214 and AP242): the model read again is equal bit by bit, and OpenCASCADE measures the same volume and area within 1e-12. 557 of 620 random designs were built with the volume that their features give, and 63 were refused because their pieces touch only along a line or in a point. The pack is written in Rust and does not run OpenCASCADE: roundings of edges in space, cuts between parts and assemblies are missing |
| `music-omr` | 16.1 | Notes are read with a pitch F1 of at least 0.95 on a public benchmark | Not met on real scans: pitch F1 is 0.849 on every fifth scan of the public OLiMPiC collection (299 systems of piano music, 16,859 notes), and half of them reach 0.925. Pitch and start together are right in 0.50 (`examples/bench.rs`). On 48 pages that were drawn from scores the network had never seen (8,502 notes), pitch F1 is 0.995 and start of the note 0.991. After the same pages were bent, tilted and blurred it is 0.995 and 0.983. A full page takes up to 15 s, so one run reads at most 3 pages |

`small-model` is a crate that several of these packs share: a language model of the Llama or Qwen2
kind that reads, runs, learns and wears adapters without anything else installed. Its tests compare
it with the numbers of other implementations. `cargo run --release -p small-model --example toy`
makes the tiny model of the tests.
