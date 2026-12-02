[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.3.1.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.3.1.md)

# Lattice AI v15.3.1 — Native Runtime, Living Studio

Release date: 2026-12-02

15.3.1 is a hardening release for the code sandbox and engine lifecycle introduced in 15.3.0. See [Code Sandbox](../SANDBOX.md) for the full boundary description.

## Highlights

- **The sandbox now fails closed through the harness.** `lattice-harness-api` adds the `sandbox` contract (`SandboxIsolation`, `IsolationLevel`, `SandboxBackend`, `SandboxReport`, `SandboxViolation`), `SandboxExecutor::isolation()`, and `ExecResult.isolation` / `ExecResult.diagnostics`. `lattice-harness::sandbox::GovernedSandbox` refuses a run before launch (`sandbox_denied`) when filesystem, network, or process-limit isolation cannot be enforced. After the run it records downgraded layers, timeouts, and memory kills as classified diagnostics. The code-sandbox role handler runs through it, and `GET /harness/status` reports the host's `sandbox` readiness.
- **Linux bubblewrap now installs a real seccomp-bpf filter.** 15.3.0 marked seccomp as required but passed no filter to `bwrap`. 15.3.1 builds the filter in Rust for x86_64 and aarch64 and passes it with `--seccomp <fd>` from a sealed `memfd`, whose close-on-exec flag is cleared only in the `bwrap` child. The filter kills foreign-architecture syscalls and refuses x32 syscalls, `ptrace`, mounts, namespace creation (`unshare`, `setns`, `clone` namespace flags), `bpf`, `io_uring`, keyrings, and module loading. `clone3` returns `ENOSYS`. Under `deny_all`, non-`AF_UNIX` sockets are refused. `loopback_only` now keeps the private network namespace instead of sharing the host network. Output over `max_output_bytes` is spooled, stdin is delivered, and CPU, address-space, and file-size rlimits apply.
- **Windows Job Objects no longer race the child, and AppContainer is real.** The child is created suspended. `AssignProcessToJobObject` is checked, a failure terminates the child, and `ResumeThread` runs only after a successful assignment. Each run gets its own AppContainer profile (`STARTUPINFOEXW` with `SECURITY_CAPABILITIES` and an explicit inherited-handle list). The container SID is granted access only to the read and write roots, and the grants are revoked after the run. No network capabilities are granted for `deny_all` / `loopback_only`. Oversized output is spooled with handles.
- **Engines load without blocking status.** `EmbeddedSlot::load()` serializes loads with a dedicated `load_lock` and no longer holds the slot write lock while weights load, so `snapshot()`, `acquire()`, and `is_loaded()` return immediately. A drop guard resets `starting` when a load is cancelled and records that it was cancelled. Turning an engine off during a load discards the loaded weights and returns `Cancelled`. Engine command failures return structured `ActionableError` bodies (`409` for cancellation).
- **Engine toggle failures are actionable in the UI.** `EngineTogglesCard` opens the actionable error dialog, with a retry for the same toggle, on network failures and 4xx/5xx responses.
- **Tooling fixes.** `cargo xtask bump-version` now edits JSON version fields in place instead of re-serializing with sorted keys. `npm run test:integration` runs the native `lattice-host` integration suites after the live front-door check. Before this fix it pointed at the Python integration directory removed in 15.3.0 and ran no tests.

## Upgrade notes

- Linux code execution requires `bubblewrap` at `/usr/bin/bwrap`, `/bin/bwrap`, or `/usr/local/bin/bwrap`, and unprivileged user namespaces must be enabled. Check `GET /harness/status` → `sandbox.ready`.
- On Linux and Windows, `NetworkPolicy::Allowlist` cannot be enforced, so the harness now refuses those runs instead of running them with host networking.
- On Windows, the program must be readable by `ALL APPLICATION PACKAGES` (system binaries and `Program Files` are) or must sit inside a granted root.

## Exact-Version Artifacts

- `dist/ltcai-15.3.1-py3-none-any.whl`
- `dist/ltcai-15.3.1.tar.gz`
- `ltcai-15.3.1.tgz`
- `dist/ltcai-15.3.1.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.1_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.1_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.3.1_x64_en-US.msi`
