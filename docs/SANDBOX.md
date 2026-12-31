[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./SANDBOX.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/SANDBOX.md)

# Lattice AI Code Sandbox

Current release: **16.2.0 — Trusted Local Workspace**.

This document covers the `sandbox_exec` boundary: what each operating system enforces, how the Rust harness decides whether a run may start, and what a caller gets back. The source of truth is the code in [`rust/lattice-harness-api/src/sandbox.rs`](../rust/lattice-harness-api/src/sandbox.rs), [`rust/lattice-harness/src/sandbox.rs`](../rust/lattice-harness/src/sandbox.rs), and [`rust/lattice-sandbox/src/`](../rust/lattice-sandbox/src/).

## One control plane

Every sandboxed run goes through the Rust harness. Backends do not decide on their own whether a run is safe enough.

1. **Contract** (`lattice-harness-api`). `SandboxExecutor::isolation(profile)` returns a `SandboxIsolation` plan for a profile before anything runs. The plan lists the backend (`macos_seatbelt`, `linux_bwrap`, `windows_job_object`) and one `IsolationLevel` (`enforced`, `not_applicable`, `unverified`) for each layer: `filesystem`, `network`, `syscall_filter`, `process_limits`, and `app_container`. `ExecResult` carries the `isolation` that applied and a `diagnostics` list of classified `SandboxViolation { kind, detail }` entries. Both fields default when absent, so older IPC payloads still deserialize.
2. **Governance** (`lattice-harness`). `GovernedSandbox` wraps the platform executor. Before launch it requires the filesystem, network, and process-limit layers to be `enforced`. If any of them is not, it returns `PolicyDenied { action: "sandbox_exec" }`, which the actionable-error layer reports as `sandbox_denied`. Nothing runs unsandboxed. After the run, `reconcile` fills in the planned isolation if the backend reported none, adds `isolation_downgraded:<layer>` for any planned layer the run did not enforce, records `wall_time_exceeded` and `memory_exceeded`, and classifies every violation (`wall_time`, `memory`, `filesystem`, `network`, `syscall`, `process`, `isolation`, `other`).
3. **Host** (`lattice-host`). The code-sandbox role handler (`rust/lattice-host/src/supervisor/role_handlers.rs`) runs `GovernedSandbox<PlatformExecutor>`, after the policy engine has approved the `Execute` action. Optional **Blender 5.3.1 `.blend` spatial exports** (`rust/lattice-host/src/gateway/spatial/blender.rs`) also run through `GovernedSandbox` with `--background --factory-startup --disable-autoexec --offline-mode`, SHA-256 TOFU binary pinning, constant-time approval tokens, `allow_subprocess = false`, `NetworkPolicy::DenyAll`, and a strict fail-closed filter (`is_benign_kernel_probe`) that tolerates only blocked macOS CoreFoundation/IOKit startup probes while rejecting any network, write, or exec violation. `GET /harness/status` includes `sandbox`, a `SandboxReport` (`backend`, `ready`, `unmet`, `isolation`) for the default workspace profile, so the UI and operators can see what the host will enforce before an agent asks for it.

## Platform backends

| Layer | macOS (`SeatbeltExecutor`) | Linux (`LinuxBwrapExecutor`) | Windows (`WindowsJobExecutor`) |
| --- | --- | --- | --- |
| Filesystem | Generated Seatbelt profile; read/write roots only | `bwrap --unshare-all`, read-only system dirs, `--ro-bind` read roots, `--bind` write roots, private `/tmp` | Per-run AppContainer; the container SID is granted read/execute on read roots and read/write/execute/delete on write roots, and the grants are revoked after the run |
| Network | Seatbelt network rules | Private network namespace (`deny_all`, `loopback_only`); seccomp also refuses non-`AF_UNIX` sockets under `deny_all` | No network capabilities for `deny_all` / `loopback_only` (AppContainer also blocks loopback) |
| Syscall filter | not applicable | seccomp-bpf passed to `bwrap --seccomp <fd>` | not applicable |
| Process limits | rlimits (CPU, address space, file size, process count), RSS watchdog, process-group kill | rlimits (CPU, address space, file size), process-group kill, `--die-with-parent` | Job Object: process memory, active-process count, kill-on-close, `TerminateJobObject` on timeout |
| Environment | Cleared, then profile variables | `--clearenv`, fixed `PATH`/`TMPDIR`, then profile variables | Cleared, `SystemRoot`, `LOCALAPPDATA`/`TEMP`/`TMP` pointing at the AppContainer's own folder (Windows requires them to start a container process), then profile variables |

A `NetworkPolicy::Allowlist` cannot be enforced directly by bubblewrap or AppContainer. Since 16.1.3, `rust/lattice-sandbox/src/linux_bwrap.rs` removes any `--share-net` fallback for allowlists and returns `HarnessError::unsupported` for non-loopback allowlists without an egress gateway (loopback-only allowlists remain isolated). On macOS, `rust/lattice-sandbox/src/seatbelt.rs` pins non-loopback allowlists to a `lattice-egress::ChildGateway` loopback port via `render_with_gateway_port` or fails closed with `HarnessError::unsupported`. Shared `sandbox-exec` and `bwrap` command construction is unified in `rust/lattice-base/src/sandbox_cmd.rs` across `lattice-sandbox`, `lattice-egress`, and `lattice-platform-agent`.

In 16.2.0, `rust/lattice-base/src/sandbox_cmd.rs` adds `ExternalModelRootsConfig`, `resolve_read_only_model_roots`, `validate_external_model_path`, `bwrap_ro_bind_args`, and `seatbelt_read_only_rules` so discovered external local model directories (managed store, Hugging Face cache, LM Studio, custom folders from `LATTICEAI_MODEL_DIRS` / `local_model_discovery.json`, and strictly opt-in `~/Downloads`) are canonicalized and granted **read-only**: `rust/lattice-sandbox/src/seatbelt.rs` (`validated_external_model_roots`, `render_with_model_roots`) permits only `file-read*` and scoped `file-read-metadata` (never `file-write*` or `process-exec`), and `rust/lattice-sandbox/src/linux_bwrap.rs` (`build_bwrap_spec_with_model_roots`) mounts them strictly via `--ro-bind` (never `--bind`), rejecting `/`, `..` traversal, symlink escapes, and non-opted-in `~/Downloads`.

### macOS: Seatbelt

- The profile (`rust/lattice-sandbox/src/seatbelt.rs`) starts from `(deny default)`. It allows reads of the system runtime directories, the program, and the read roots, and writes only to the write roots.
- Since 15.8.0, `file-read-metadata` is scoped the same way. A run may `stat` the system links (`/`, `/private`, `/var`, `/tmp`, `/etc`), the exact ancestor directories of its own roots (as literals, never subtrees), the readable trees, and the program. Before 15.8.0 the profile allowed metadata reads everywhere. Sandboxed code could not read `~/.ssh/id_ed25519`, but it could learn that the file existed, its size, and when it changed, and it could walk the home directory tree. `tests/sandbox.rs::paths_outside_the_roots_cannot_even_be_probed` runs a real Seatbelt process to show that a sibling of a granted root is now invisible.
- **Deprecation plan.** Apple marks `sandbox-exec` and `sandbox_init` as deprecated, but they still ship and run on current macOS, and no public replacement exists for confining an arbitrary child process. Lattice handles this in three steps:
  1. **Detect.** The executor runs only the fixed `/usr/bin/sandbox-exec`. If it is missing or a run cannot apply the profile, the plan reports `unverified` and `GovernedSandbox` refuses the run. There is no unsandboxed fallback.
  2. **Contain the blast radius.** The policy text lives in one generator, and tests check the generated profile, so moving to another enforcement point does not change the policy.
  3. **Migrate.** The target is an App Sandbox helper: a signed XPC service with the `com.apple.security.app-sandbox` entitlement and per-run security-scoped bookmarks for the roots. It needs the Developer ID signing that release builds do not have yet. Until then, Seatbelt stays the macOS backend. If a macOS release removes it, `sandbox_exec` is refused on that machine and nothing runs unconfined.

### Linux: bubblewrap with seccomp

- `bwrap` is used only from the fixed paths `/usr/bin/bwrap`, `/bin/bwrap`, or `/usr/local/bin/bwrap`. If none exists, the plan reports `unverified` and the harness refuses the run.
- The filter is built in Rust (`rust/lattice-sandbox/src/seccomp.rs`) for x86_64 and aarch64. A syscall from a foreign architecture kills the process. x32 syscalls on x86_64 return `EPERM`. The filter returns `EPERM` for `ptrace`, `mount`/`umount2`/`pivot_root` and the new mount API, `unshare`, `setns`, `clone` with any namespace flag, `bpf`, `perf_event_open`, `userfaultfd`, `io_uring_*`, keyring calls, module and kexec loading, `process_vm_*`, `open_by_handle_at`, and similar calls. `clone3` returns `ENOSYS` so libc falls back to `clone`, which is filtered. Under `deny_all`, `socket()` for any family other than `AF_UNIX` returns `EAFNOSUPPORT`.
- The compiled program is written to a `memfd` created with `MFD_CLOEXEC | MFD_ALLOW_SEALING`, then sealed against writes, growth, shrinking, and further sealing. Only the forked `bwrap` child clears `FD_CLOEXEC`, in `pre_exec`, so no other process spawned concurrently inherits the descriptor. The parent closes it right after spawn.
- If `bwrap` cannot build the sandbox (for example, when unprivileged user namespaces are disabled), the run fails with an internal error. It never falls back to running without the sandbox.

### Windows: Job Object with AppContainer

- The child is created with `CreateProcessW(CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT)`. `STARTUPINFOEXW` carries `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` (AppContainer SID plus capabilities) and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, so the child inherits only its three pipe handles.
- `AssignProcessToJobObject` is checked. If it fails, the suspended child is terminated with `TerminateProcess` and the run returns `HarnessError::Internal`. `ResumeThread` runs only after a successful assignment, so no child code runs outside the job. A suspended child that is never resumed is terminated on drop.
- AppContainer profiles are named `lattice.sandbox.<run id>`: unsafe characters are replaced, and names are cut to 64 characters with a hash suffix. A profile is created for each run (or derived if one exists already) and deleted afterwards. ACL edits are serialized per executor.
- The program itself must be readable by `ALL APPLICATION PACKAGES` (system binaries and `Program Files` are), or must sit inside a granted root.
- A sandboxed program may not read the top folder of a disk, from which Node follows links. Builds therefore run with `NODE_OPTIONS=--preserve-symlinks --preserve-symlinks-main` on Windows. A project whose packages are linked together, as pnpm does it, may load a package twice.

## Output spooling

All three backends share `StreamSpooler` (`rust/lattice-sandbox/src/output.rs`). Each stream is captured up to `SandboxConfig::spool_ceiling_bytes`. When a stream exceeds `ResourceLimits::max_output_bytes`, the full captured text is persisted through `OutputSpool::persist` (`FileSpool`, under `<data dir>/spool/<run id>/`, mode `0600`). The result then carries the head of the stream, a truncation notice that names the handle, and `stdout_handle` / `stderr_handle` with size and SHA-256.

## Prerequisites

| Platform | Requirement |
| --- | --- |
| macOS | `/usr/bin/sandbox-exec` (built in) |
| Linux | `bubblewrap` at one of the fixed paths and unprivileged user namespaces enabled. On Ubuntu 24.04 or later, AppArmor may restrict them (`kernel.apparmor_restrict_unprivileged_userns`). |
| Windows | Windows 10 or later (AppContainer and Job Objects). No extra installation. |

Check `GET /harness/status` → `sandbox.ready` and `sandbox.unmet` after installation.

## Tests

- `cargo test -p lattice-harness-api sandbox` — contract, readiness, and violation classification.
- `cargo test -p lattice-harness sandbox` — pre-launch refusal, reconciliation, and downgrade reporting.
- `cargo test -p lattice-sandbox` — the seccomp program, evaluated by a BPF interpreter in the tests for both architectures, `--seccomp` argument placement, Windows quoting, environment blocks, AppContainer names, and spooling. `tests/platform_sandbox.rs` runs real bubblewrap and seccomp executions on Linux (skipped when bubblewrap cannot create namespaces) and real Job Object and AppContainer executions on Windows. `src/windows_launch.rs` covers failed job assignment, job termination, and starting a child inside an AppContainer.

## Builds and tests of a workspace

`lattice-agent::tools::bench::CodeBench` runs build and packaging scripts and the tests an agent writes. The host passes it a `GovernedSandbox`. Without one, or when a limit cannot be enforced, nothing runs.

- A script reads and writes its workspace and an empty home folder, and reaches only this machine. Links from the workspace to folders outside it cannot be followed. A deploy script leaves this sandbox only when `LATTICEAI_DEPLOY_HOSTS` lists hosts. It then runs behind the gateway that opens those hosts.
- A new or changed test runs on a copy of the files it imports, without network. The copy is then broken in one place at a time, such as a turned comparison or a missing return value. A case that never fails checks nothing, so the file is refused and the model is told which case it was.
- A test written before its code is judged again before the run ends. JavaScript and TypeScript with `node:test`, and Python with `unittest` or plain `test_*` functions, are supported. Any other test, one that fails, and one whose code cannot be found stay undecided, and the run ends as `NEEDS_REVIEW`.
- Node.js or Python must be installed outside the workspace.
