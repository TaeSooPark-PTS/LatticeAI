[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../../docs/ko/crates/lattice-agent-ARCHITECTURE.md)

# `lattice-agent` — the domain map

Five groups in the 41-crate workspace, one rule: **the kernel decides, the surface carries.** Every module
lives in the group that names what it is for, and every group's `mod.rs` states
what belongs in it, what must never go in it, and its invariants. Read those
first — this page is the index, they are the contract.

```
surface/   HTTP in, HTTP out — and the client out to the Python compute worker
   │       router · looproutes · runbody
seam/      gateway_wire · worker
   │  calls, never decides
kernel/    the agent loop, and every decision that can refuse
   │       agentloop/ (mod · execution/ · guided/ · planning · verification ·
   │                   fallback · gates · recovery · harness)
   │       policy · mode · permission · breaker · governor · proposals
   │       state · transcript · trace · plan · profile · probe · runs
   │       workflow/ (dag · executor · recovery · store · sqlite_store · handoff)
   ├── lattice_text::parse   untrusted model text in, typed values out
   │             action · channel · inference · pyliteral · pyshlex
   ├── lattice_text::sanitize   the bytes a run is about to write (imported directly)
   │             extract · validate · repair · salvage · python · text
   └── tools/    what a tool does, and the ground it may do it on
                 catalog · host · sandbox · command · exec · authorize · documents
                 args · files · shell · vault · desktop · render · scaffold · local
                 native_readonly · web · pointer · safe_io

prompts/   the words the model is given when the caller supplies none
           mod (the three roles) · guided (the decomposed turns)
```

The kernel calls tools through their execution interfaces. The native host consumes kernel policy types. Keep HTTP transport in the surface and keep parsing and sanitization independent of execution policy.

The executor builds an `ExecutorFrame` from the active profile, session, plan, corrections and bounded transcript. The live loop renders its established text layout. The local performance example can replay the same recorded inputs and measure a multi-message layout without dispatching the actions a model predicts. Both renderers consume the same frame.

The parser implementation lives in `rust/lattice-text/src/parse/`. Both backend and agent probes use its action scorer, numbered-choice parser and profile verdict. The agent owns model calls, cache persistence and profile overrides. Callers import `lattice_text::parse` directly; the kernel profile and probe modules keep only the agent-owned parts.

Source documents enter the graph through the ingestion routes. File format parsing and incremental chunk sync belong in `lattice-ingest-pipeline`. The shared code AST used during ingestion and retrieval lives in `lattice-code-grammar`.

The write sanitizer, Python diff, and untrusted-text helpers live in `rust/lattice-text/`, and the change-proposal store lives in `rust/lattice-auth/src/governance/` beside the default policy engine. Callers import `lattice_text` and `lattice_auth::governance` directly, so `lattice-sandbox` and `lattice-ipc` reach the proposal store without depending on this crate.

The parser caches the result of compiling each built-in expression. Action decoding returns an error when a required expression fails to compile. Optional format repairs can decline a match. The caller continues to receive the repairs applied to each accepted action.

## Kernel vs surface

The kernel is what would still be worth having with no HTTP server attached: the
state machine, the gates, the run's own record. The surface is transport on both
edges — the axum routes callers reach us through, and the `worker` client this
process reaches Python compute through. A handler that answers "is this allowed"
itself has forked `kernel::permission`; a kernel module that knows how a caller
phrased something has been handed the wrong argument.

## Native tools and the harness

`tools/host.rs` dispatches registered native tools after kernel policy. `tools/pointer.rs` uses the pointer actuator injected by the host; without one it refuses. `tools/safe_io.rs` keeps workspace I/O handle-confined on Unix and Windows. The model-agnostic execution orchestrator lives in `lattice-harness`; do not confuse it with the single-agent profile selection and guided tool loop described below.

## The small-model harness

The product runs on whatever model fits the machine, and a 0.5B model is not a
smaller 70B — it is a model that cannot hold a tool-call contract at all. Three
pieces answer that, and none of them names a model:

**Three dials, one of which stops asking for JSON.** `kernel/profile.rs` adds
`guided` beside `standard` and `compact`. Under `guided`, `kernel/agentloop/
guided.rs` decomposes a step into micro-turns: *"choose an action — one
number"* against the run's real numbered catalog, then one turn per required
argument (`path` on one line; `content` as free-form text, with no JSON
escaping anywhere near it). **The harness assembles the action struct**, and
hands it to `Runtime::perform_action` — the same tail every mode runs, so the
gate chain, the loop guard, the pre-write snapshot and `sanitize_write_content`
are identical. Verification gets the same treatment: a closed `PASS`/`FAIL`
question plus one line of reason, judged by the same evidence and coverage
gates a JSON verdict passes. Nothing here is a shortcut past governance, only
past the JSON.

**Structure by construction on the seam.** `Completion::prefix` forces the
completion to *begin* with given characters — `compact` sends
`{"thoughts": "`, so a preamble, a markdown fence or a `<|channel|>` frame
stops being something the model can emit rather than something the repair chain
undoes. The worker prefills it into the prompt after the generation marker and
guarantees the returned text starts with it. A token-level JSON grammar was
considered and **not** shipped: it needs a tokenizer-aware incremental parser
and a per-token Python callback on the single MLX executor, and `guided` already
gives the same guarantee at zero per-token cost by not asking for JSON at all.

**A measurement, not a guess.** `kernel/probe.rs` asks the model two fixed
questions once — emit this action object (whose content carries a newline and a
quote, the two characters that break weak models inside a JSON string), and read
this three-row menu — scores the first with the loop's *own* parser, and picks
the dial: clean → `standard`, repaired → `compact`, unparseable → `guided`. The
verdict is cached per model id **and crate version** under the data directory.
`LATTICEAI_AGENT_PROFILE` still pins any dial and outranks everything;
`LATTICEAI_AGENT_PROBE=0` switches measuring off. The size regex survives only
as the prior for when no measurement is possible. Probing is a **port**
(`LoopDeps::probe`), off in `LoopDeps::new` and on at the wire, so no harness or
frozen trajectory silently pays for two completions and a write under `$HOME`.

**Self-correction, downward only.** A probe asks a toy question once; a real
task is harder. A run that was measured `standard`/`compact` and then spent its
whole format budget producing nothing — copying the worked example, or emitting
nothing parseable — **demotes itself to `guided` and finishes there**
(`execution::Runtime::demote_to_guided`). Three conditions guard it: the dial
must have been *measured* (a caller that injected one keeps it), it must not
already be `guided`, and the run must have no execution evidence yet. It never
promotes.

**When the model stops steering, the plan does.** The escape hatch
(`kernel/agentloop/fallback.rs`) has two halves and they run in that order:
`direct_plan_path` dispatches the plan's own **non-write** steps — plus, once,
a `skill.` row the *request itself named* — through `Runtime::perform_action`,
the same tail every dial runs; then `direct_file_path` writes the plan's files
with those results in front of the content turn. Nothing here is invented: every
name and argument comes from the plan this run already produced, a name the
catalog does not carry is skipped, and a step that already succeeded is not
re-run. It exists because the file half alone could only write: a plan of *read
the README, then summarise it* reached the write with no README in sight and a
live model fabricated the summary, and a plan of one `list_dir` or one
`mcp.grep` produced nothing at all. A run that is failing the same way twice —
the same action, the same arguments, the same tool error — takes the same hatch
(`guided::REPEAT_FAILURE_LIMIT`, enforced on all dials) rather
than spending its whole step budget on a refusal it has already had.

**Refusing our own text.** Weak models continue the nearest complete shape, and
in an agent turn that is the prompt. The loop refuses to act on its own words:
a `write_file` whose `content` is `prompts::WRITE_EXAMPLE_CONTENT` verbatim is
recorded as `COPIED_EXAMPLE` and written nowhere, a guided answer that opens
with one of our own instruction lines has that line stripped
(`guided::answers::strip_echoed_lines`), and the critic's placeholder reason is
blanked rather than shown. All of these compare against constants this crate
owns, so none of them can ever reject a genuine answer.

**One catalog for three kinds.** `tools/catalog.rs` is the single vocabulary:
native tools from the run's policy table, `mcp.<tool>` from the host's MCP
surface, `skill.<name>` from the skill registry — one numbered menu, one set of
argument signatures, one dispatch decision. `resolve` routes a prefixed name
whose bare form the run governs to the **native** path, which is the stricter of
the two governance chains; only a name the run has no policy for reaches the
host's `ToolCatalog` port. A skill is stated to be guidance rather than an
executable: choosing one returns its `SKILL.md`, which the loop then keeps in
front of the model, and the run still has to pick a real tool. `lattice-host`'s
`gateway/agent_catalog.rs` is the product implementation, reading the very
directory `POST /mcp` scans.

**A skill the request names by name is consulted first.** When the user's own
sentence names an installed skill by its catalog name — e.g., `using the
code_review skill, …` — the harness performs that one consult deterministically as the
run's first step, on every dial, and then hands control straight back to the
model (`execution::Runtime::consult_named_skill`). The `SKILL.md` lands on the
transcript, where the executor prompt and the guided brief already read it, and
nothing else changes: no tool is chosen for the model, no file is written, and
the model still decides what to do and authors every byte of it. **This is
honouring an explicit user instruction, not the harness doing the choosing** —
naming an installed skill *is* the instruction to read it, the same way a
slash-command is, and the run that ignores it has ignored the user rather than
exercised judgement (a live gemma-4-e2b did exactly that on three attempts out
of three). It fires only when the request names a skill row this run actually
offers, only before anything has executed, and only once per run; a request that
names none leaves the choice entirely to the model, as it always did.

**MCP dispatch:** `lattice_platform_agent::toolsurface::mcp::dispatch_for_agent` is
public and is the same `check_governance` `POST /mcp` runs. `resolve` still
sends a prefixed name the run already governs through the kernel's stricter
chain; a name the run does *not* govern reaches `PlatformCatalog::execute`,
which calls that symbol. A governance refusal, an unknown tool, or a missing
tool surface is a tool error — never a bypass.

## Where do I add…

**…a new tool?** `tools/`, in the file named for what it *touches* — `files` for
workspace files, `vault` for the brain/Obsidian vault, `shell` for subprocesses,
`desktop` for OS actuation, `render` for document creators, `scaffold` for
project templates, `local` for paths outside the workspace. Then add the name to
`tools::host::MUTATING_TOOLS` (or `RENDER_TOOLS`) and the arm to the dispatcher
in `tools/host.rs`. `is_native` follows from those tables. Every path resolves
through `tools::sandbox::Workspace::resolve`; every write passes
`lattice_text::sanitize::sanitize_write_content`. Do **not** add a permission check —
the kernel already said yes.

**…a new parse rung?** `lattice-text/src/parse/action.rs` (or `lattice-text/src/parse/channel.rs` for a new
model-family frame). Append it to the ordered chain — cheapest and most literal
first — and **name it in the returned `repairs` list**. A rung that repairs
silently is a bug: it hides exactly the weak-model regression the list exists to
show. Never let a rung supply a tool name, path or argument the model did not
write.

**…a new prompt?** `prompts/mod.rs`, as a constant plus the test that feeds it
through the real parser. A caller-supplied prompt always wins; the built-in only
fills a blank. Tool names come from the run's policy table, never a second list.

**…a new gate or verdict?** `kernel/`, and it fails **closed**: the unknown case
is a refusal, an unreachable verifier is `NEEDS_REVIEW`, a policy-less tool is
its most dangerous plausible class. Order is the contract — the gate chain in
`kernel/agentloop/gates.rs` and the priority chain in
`kernel::permission::block_reason_for_tool` are pinned by the frozen goldens
under `rust/fixtures/agent/`, and reordering them is a behaviour change.

**…a new route?** `surface/`, with its body in `runbody.rs` and its 400 through
`surface::bad_request`. The route translates, calls the kernel, translates back.

**…a model handoff?** `kernel/workflow/handoff.rs` (15.4.0). `build_handoff`
turns a durable run into a `lattice.workflow.handoff.v1` checkpoint: completed
steps with their idempotency keys and artifacts, remaining steps, open
questions (failures and pending approvals), evidence node ids, and receipts for
approved steps, bound by SHA-256. The receiving model's side calls
`DurableWorkflowStore::accept_handoff`, which goes through `load_scoped` and
refuses a tampered body, another workflow or workspace, a ledger that no
longer holds a step the checkpoint calls completed, and a checkpoint that leaves
out a completed step or differs from the run in any other way. A run notes every
handoff it gives out (`WorkflowRunRecord::issue_handoff`) and accepts each one
once, for the named receiver only. Only the returned remaining steps may run
next. `kernel/multi_agent_handoff.rs` uses the same checkpoint between the roles
of a multi-agent run and also compares the blackboard with the receipts.

## Public API Surface

`src/lib.rs` exposes only the canonical domain groups (`kernel`, `prompts`,
`seam`, `surface`, `tools`) and `VERSION`; parsing and write sanitization live in
`lattice-text`. Every internal
and external caller imports directly from canonical paths (e.g.,
`lattice_agent::kernel::state`, `lattice_agent::tools::sandbox`,
`lattice_agent::surface::looproutes`).

## Run invariants

Before starting a stream or consuming a resume approval, `surface/looproutes.rs` asks `CompletionTransport::for_run` to check the planning, execution and review models. On resume, the handler first applies any execution and review model changes to a copy of the saved request. It uses the same choices for the check and the restored run. The host binds the verified caller's network restrictions to that run. A fallback worker receives the local-only requirement too. A refusal leaves the approval available until it expires.

Each pause gets a fresh run ID. After the checks, `AgentRunStore::delete`
takes a nonblocking exclusive lock on that run's file and holds it through
removal. This prevents two store instances from unlinking the same record
concurrently. Approval, cancellation and expiry all use this operation.
A missing or locked record returns 404. Other removal errors return 500.
Only a successful removal with an unexpired approval can reach
`Runtime::approve`. A failure after removal cannot restore the approval or
guarantee that a tool finished.

Record every completion, parse failure, recovery, repair, correction, tool outcome and retry in `kernel/trace.rs`. Return the loop summary even on failure. Keep `kernel/agentloop/verification.rs` fail-closed and send unverifiable results to review as `NEEDS_REVIEW`. In `kernel/workflow`, checkpoint before and after each step, replay by SHA-256 ledger key, compare approval tokens in constant time and restore pre-write snapshots on terminal failure.

The executor frames bounded read-only, web, knowledge, MCP and command results as untrusted data through `lattice_text::untrusted`. The critic uses the same guard, also for the answer it judges, because that answer may quote a file. The guard recognizes frame tags and chat markers in any case, width and spacing and with invisible characters inside. A local file that gives the assistant orders counts as untrusted input, so the outbound proxy refuses requests made after reading it. Guided arguments, fallback findings, synthesis and verification frame bounded evidence before including it in prompts. Preserve structured transcripts for replay and grounding. Web redaction still runs before framing. Injection signals are advisory and never grant permissions.

## Learned procedures

`kernel/procedure.rs` compares finished runs and drafts a `Procedure`: the shape of the request, its parameters and argument templates filled from the request or from earlier results. A draft needs three runs that agree, must come out the same without the last one and must reproduce what that run did. `kernel/agentloop/learned.rs` uses an approved one in place of the planner, the calls and the critic. Every call still passes through `perform_action`, so policies, change proposals and approvals apply as before. The model takes over when a step fails, when the person edited the plan or when no fixed answer was learned. `ProcedureBook` is the port; `lattice-platform-agent` stores the runs and decides what is approved.

## Taking changes back

`tools/journal.rs` defines `RunJournal`, which travels with the `Workspace` of one run. `safe_io`, the local writer and the vault writer pass every write through it, and `NativeTools` notes each action of tier A3 or A4 before it runs. If the earlier state cannot be kept, the write is refused. `kernel/agentloop/undo.rs` settles a run: its changes stand after `DONE` or `NEEDS_REVIEW` and are taken back otherwise, also when the future of the run is dropped. After that the journal refuses late writes. What cannot be taken back turns the run into `NEEDS_REVIEW`. The host supplies the storage through `LoopConfig::journals`. Without it the loop keeps its in-memory snapshots, which now leave files that are not text alone.

## Tests that notice a defect

`tools/bench` runs project code through the `SandboxExecutor` the host supplies as `LoopConfig::bench`. `project.rs` collects what a test imports, `mutants.rs` makes the defects and `prove.rs` judges every case. `kernel/agentloop/test_gate.rs` asks it before a test is saved or proposed and again before the run ends. The response lists each test under `tests`. See the [sandbox rules](../../docs/SANDBOX.md).

## Proof of every changing step

`tools/proof.rs` leaves two records in the audit chain for each call of tier A3 or A4: one before it runs and one with how it ended. The first holds the policy, who allowed the call, hashes of its arguments and of the request and steps it rests on, and the state of its file. The second holds the state afterwards and whether what the call was for is really there. `lattice_auth::step_proof` links the records of a run and checks them. A call whose first record cannot be stored does not run. If the second cannot be stored, nothing more is changed and the run ends as `NEEDS_REVIEW`. Changing MCP calls and workflow steps leave the same records, but without the state of a file.

`GET /api/agent/changes/{run_id}/proof` and `GET /workflows/api/runs/{run_id}/proof` return the records. To check them elsewhere, take each `proof` without `proof_hash`, write it as JSON with sorted keys and no spaces and compare its SHA-256 with `proof_hash`. `prev` must be the hash of the record before it. The records do not carry a signature, so whoever can rewrite the whole audit store can also make a new chain. Keep the `head` of the chain elsewhere to notice that.

## Execution ownership

Reading a checkpoint has no recovery side effects. A serial or parallel executor first acquires the workflow's file lock beside its database. Only that executor may recover abandoned steps and use their receipts. Closing its handle releases the lock, including after a process exit. The governor records a digest of the resolved root with each staged edit. Relative paths still belong to that root when reviewed.
