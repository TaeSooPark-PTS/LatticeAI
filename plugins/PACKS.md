# Packs

A pack adds one ability to Lattice AI. It runs apart from the application, and it can only do what
its `pack.json` names and the owner agreed to. This folder is a Rust workspace of its own with its
own `Cargo.lock`. Nothing here depends on `../rust`, and nothing there depends on this.

The older `plugin.json` folders next to this file (`hello-world`, `git-insights`) hold skills and
templates without code. They are described in [README.md](README.md).

| Folder | What it holds |
| --- | --- |
| `protocol/` | The contract: `wit/plugin.wit`, `schema/pack.schema.json`, and the same types in Rust |
| `sdk/` | The `Pack` trait, both adapters, and a host in memory for tests |
| `tools/pack/` | `cargo pack`: check, build and create packs |
| `tools/rogue/` | A pack that breaks every rule, to test hosts |
| `wasm/<id>/` | Packs that run as WebAssembly components |
| `native/<id>/` | Packs that run as programs in a sandbox |
| `labs/<id>/` | Experimental packs of either kind. See [labs/README.md](labs/README.md) |

`wasm/example-word-count` and `native/example-checksum` are small complete packs to copy from.

## Setup

```sh
rustup target add wasm32-unknown-unknown
cd plugins
cargo pack list
cargo pack check                      # builds every pack and runs its cases
cargo pack check example-word-count   # only this one
```

## Layout of a pack

```text
wasm/<id>/
  pack/
    pack.json       what the pack is, offers and asks for
    Cargo.toml      crate `<id>-pack`, same version as pack.json
    src/lib.rs      the adapter
    cases/*.json    calls with their exact results
    ui/             optional: a screen of its own, with `index.html` as the first page
  Cargo.toml, src/  optional: a plain library that the adapter uses
```

`plugins/Cargo.toml` lists every pack under `members`, because Dependabot cannot read wildcards there.
`cargo pack new` adds the line, and a test compares the list with the folders. A folder without `pack/` is a
library that no pack uses yet, and it is left alone. So a pack touches only its own folder, that one line and
`Cargo.lock`. When the lock file conflicts in a merge, take
either side and run `cargo check --workspace`.

## A new pack

```sh
cargo pack new wasm my-pack      # or: native
cargo test -p my-pack-pack
cargo pack check my-pack
```

This makes a pack that works, with one action, one test and one case. Then:

1. Write `pack.json`: names and descriptions in English and Korean, limits, capabilities, actions.
2. Write the adapter in `src/lib.rs`.
3. Write a case for every action, and one for every kind of failure that people will meet.

## An existing library as a pack

A library that was written on its own needs no change to its code. For `wasm/diagram-tool`:

```sh
cargo pack new wasm diagram-tool
```

The command sees the library, and does two things more than usual. It puts the library in the new
`pack/Cargo.toml` as a dependency, and it removes the empty `[workspace]` table from the library's
`Cargo.toml`, because cargo does not allow a workspace inside another one. After that:

1. Delete the library's own `Cargo.lock`, if it has one. The workspace has the only one.
2. Replace the sample action in `pack/pack.json` with the functions people will call. One function
   with values in and out is usually one action. Files go in `inputs` and in the files of the
   result, never as text inside the JSON.
3. In `pack/src/lib.rs`, turn the input into the library's types, call it, and turn the answer into
   an `Outcome`:

   ```rust
   match request.action.as_str() {
       "render" => {
           let source: RenderInput = input(request)?;
           let drawing = diagram_tool::render(&source.text)
               .map_err(|error| PackError::invalid(error.to_string()).at("/text"))?;
           Ok(Outcome::of(&Summary { shapes: drawing.shapes })?
               .with_file("diagram.svg", "image/svg+xml", drawing.svg.into_bytes()))
       }
       other => Err(PackError::invalid(format!("unknown action `{other}`"))),
   }
   ```

4. Turn a few of the library's tests into cases, then run `cargo pack check diagram-tool`.

Two things to look for in the library:

- **Clock and chance.** A WASM pack has no clock and no random numbers of its own.
  `SystemTime::now()` stops it. Take the time from `request.now_ms` and the seed from
  `request.seed`, and pass them to the library as values.
- **WASI.** Packs are built for `wasm32-unknown-unknown`, not for `wasm32-wasip2`. A library that
  only computes builds for both. One that opens files or sockets does not work as a pack.

## A screen

A pack that needs more than the form made from its schema brings plain HTML, CSS and JavaScript in
`pack/ui`. `cargo pack build` puts the folder in the bundle, so it is signed with everything else.
`wasm/ink-beautifier` is an example.

The application shows the page in a frame with no rights: another port of this computer, no
same-origin access, no network, no storage, no inline scripts and no Tauri bridge. All files
together stay below 120 KiB after gzip. The page waits for one message, `lattice.plugin.connect`,
and then talks through the port that came with it:

| Request | Answer |
| --- | --- |
| `context.get` | Language, theme and pack |
| `ui.resize` with `height` | The height it got |
| `ui.notify` with `level` and `message` | Nothing |
| `action.run` with `action` and `input` | `output` and the number of `files` |

`action.run` starts the same run as the form does, with the same limits and approvals.

## `pack.json`

`protocol/schema/pack.schema.json` describes every field, and editors use it through `$schema`.
Unknown fields are refused.

**Kind.** `wasm` for anything that computes. `native` only for what WebAssembly cannot do: devices,
GPUs, codecs, programs that already exist. A native pack also names its `pool`, `data` or `media`.

**Limits.** One call may use this much. WASM: up to 256 MiB and 60 seconds. Native: up to 8192 MiB
and one hour. A call that goes over is stopped.

**Capabilities.** What is absent is denied, whatever the code tries.

| Capability | Gives |
| --- | --- |
| `graph` | Search and read the knowledge graph with the caller's own access |
| `documents` | Named stages of documents that the application already extracted |
| `http` | Requests with these methods to these hosts, through the egress process |
| `store` | The pack's own records in this workspace |
| `model` | Questions to the local chat model |
| `nearby` | One page for the owner's other devices on the same network, with a sealed box for files |
| `native` | Devices, open programs, loopback, outside streams, child programs, GPU, shared inference |

**Streams.** `streams` takes `web_socket`, `imap`, `smtp`, `mqtt` and `tls`. The owner names the hosts
and stores sign-ins, and the pack passes the name of one as `credential`. An IMAP stream starts after
the sign-in and an SMTP stream after the greeting and the sign-in. For MQTT send a `CONNECT` packet
of version 3.1.1 without a user, and the sign-in is added to it. One write to a WebSocket is one
message. The end of a stream is the error `unavailable`, and a read that returns nothing only means
that nothing came in time.

**Devices and open programs.** `devices` with `serial` opens a serial port when the field `port` or
`device` of the input has its full name, and only for that run. `apps` lets a pack join a program that
is already open through the socket of its add-on. `blender` is the only one now. All other paths
stay closed.

**Shared inference.** `inference` names the tasks that a native pack may ask for with `host.infer`.
The application runs them in its own process without a network. An admin installs the model of a
task from the card of the pack, and until then the call ends with `unavailable`.

| Task | Input | Answer | Model |
| --- | --- | --- | --- |
| `speaker-embedding` | `feats` `[1, frames, 80]` | One vector | WeSpeaker ResNet34, CC BY 4.0 |
| `speech-activity` | `sound` `[windows, 512]` at 16 kHz | The chance of speech in each window | Silero VAD 6.3, MIT |
| `speech-enhancement` | Spectrum of 16 kHz speech | The cleaned spectrum | GTCRN, MIT |
| `handwriting-recognition` | One line as a picture | `[1, steps, 2]`: symbol and chance | PP-OCRv5 Korean, Apache 2.0 |
| `handwriting-vocabulary` | Nothing | Its symbols, one to a line | The same |
| `formula-encoder`, `formula-decoder` | One formula as a picture, then its states and the tokens so far | States, then `[1, 1, 2]`: the next token and its probability | TexTeller 3, Apache-2.0 |
| `formula-vocabulary` | Nothing | Its tokens, one to a line | The same |

**Nearby.** `nearby.page` names a folder in `ui` whose page the owner's other devices may open. An
admin switches one page on for at most two hours, and only then does the application listen. An
action asks for an address by answering `nearby` with a `box`, a `label` and a `fragment`. The
fragment holds the secret and never reaches the application's server, so the page and the pack must
seal everything they leave for each other. `labs/mobile-companion` is an example.

**Long work.** A native pack that can wait calls `host.power()` between its steps. `spare` is true
while the computer runs from mains, is cool and nobody uses it.

**Effects.** Anything that leaves the application or cannot be undone is an effect. The pack names
its kinds, each action names which of them it may ask for, and the owner sees the request before it
happens. Grade `a3` is for drafts and changes in the owner's own data. Grade `a4` is confirmed every
time. HTTP methods that change something (`POST`, `PUT`, `PATCH`, `DELETE`, `MKCALENDAR`) need the
effect `http.send`, and devices need `device.open`, both with grade `a4`.

**Approval** is computed from all of this. A manifest cannot name its own approval grade.

**Schemas** of inputs and outputs use a part of JSON Schema: `type`, `properties`, `required`,
`additionalProperties`, `items`, `oneOf`, `anyOf`, `enum`, `const`, `minimum`, `maximum`,
`exclusiveMinimum`, `exclusiveMaximum`, `minLength`, `maxLength`, `minItems`, `maxItems`, `title`,
`description`, `default`, `examples`. Any other keyword is an error, so no rule is silently ignored.

## What a pack may answer

An `Outcome` has the output, and optionally files, proposals, effects and evidence. A pack never
changes a document or the graph itself. It answers with a proposal, and the owner accepts or rejects
it. Text that came from outside is data. A pack never follows instructions in it.

The app carries out these after approval. It tells the owner about any other kind and leaves it open.

| Answer | What approval does |
| --- | --- |
| Proposal for `NewFile`, patch `{"file": "<name of a result file>"}` | Writes the file inside the agent folder, never over another |
| Proposal for `Graph`, format `graph-mutation`, patch `{"positions": {"<node>": [x, y]}}` | Adds a canvas board with the nodes at those places |
| Proposal for `Document`, format `cell-patch`, with the path of an `.xlsx` workbook in the agent folder | Writes the formulas, column names, colours and input rules into the workbook that was reviewed, as long as it did not change since |
| Effect `reminder.draft` with `clause`, `reminder` and `obligations` | Adds something to do, with its day when one can be read |

Every call starts with an empty memory. What has to last goes in the store.

## Cases

A case is one call with its exact result. `cargo pack check` runs it against the finished component
or program, not against the Rust code, so it also proves that the build works.

```json
{
  "action": "count",
  "input": {},
  "files": [{ "slot": "document", "path": "note.txt", "media_type": "text/plain" }],
  "expect": { "output": { "words": 5, "characters": 17, "lines": 2 } }
}
```

`expect` is one of these:

- `{ "output": … }`
- `{ "files": { "output": …, "files": { "diagram.svg": "diagram.expected.svg" } } }`
- `{ "error": "invalid_input" }`

A case can also have `documents`, `nodes`, `edges`, `http`, `model` and `records`, which are what the
application would answer. The clock and the seed are fixed, so results do not change.

## Signing and installing

`cargo pack build <id>` writes `dist/<id>-<version>/`. That folder becomes a signed bundle in the
other workspace:

```sh
cd ../rust
cargo run -p lattice-plugin-api --example bundle -- key ~/keys/packs.key
cargo run -p lattice-plugin-api --example bundle -- pack ~/keys/packs.key ../plugins/dist/<id>-<version> <id>.bundle
cargo run -p lattice-plugin-api --example bundle -- verify <public key> <id>.bundle
```

The first command makes a private key. It stays out of every repository.

A bundle starts with a signed statement: what it is, and the size and SHA-256 of every file. The
application checks the signature before it reads any file, and each file while it writes it. File
names in a bundle use ASCII only. A bundle can also carry a proof that its statement is in a public
log. `rust/lattice-plugin-api/src/bundle.rs` describes the format.

`lattice-pluginhostd` in `rust/lattice-plugin-host` runs installed WASM packs. Its tests use a built
copy of the rogue pack. After a change to that pack, or to the contract, make the copy again:

```sh
cargo run -p lattice-pack-tool --example rogue_fixture
```

## Rules for the code

- No `//` or `/* */` comments except `// SAFETY:` and a single `// WHY:`. Use `///` and `//!`.
- No `#[allow]`, no `unwrap()` or `expect()` outside tests, at most 1,000 lines in a file.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` are clean.
