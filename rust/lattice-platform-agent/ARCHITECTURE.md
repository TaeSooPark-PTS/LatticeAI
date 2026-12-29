[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../../docs/ko/crates/lattice-platform-agent-ARCHITECTURE.md)

# lattice-platform-agent

In the 41-crate workspace this L4 crate exposes agent operations to the host. It consumes L3 [platform](../lattice-platform/ARCHITECTURE.md) state and [agent kernel](../lattice-agent/ARCHITECTURE.md) execution policy.

## Governance

`governance` owns automation, hooks, the workflow designer, change proposals and review handlers. Inject the shared `lattice_platform::review_queue::GovernanceState`. Keep membership, the review ledger and the workspace writer in L3. Stage existing-file changes with their base SHA and return HTTP 409 if the base changed before approval. Use `lattice_auth` for authentication, proposals and audit events.

`taught_tasks` asks the loaded model for rules of a taught task. `lattice_knowledge::task_spec::suggest` screens the answer, and the owner alone adopts a proposal. `lattice_knowledge::task_spec::guard` refuses instructions taken from documents when a revision is saved and again when it is activated.

## Tools

`toolsurface` owns MCP, HTTP tools, plugins, marketplace, agents, the agent registry and computer use. Classify HTTP tools in `tools::governance_for`. Route agent MCP requests through `toolsurface::mcp::dispatch_for_agent` to apply the same governance as `POST /mcp`. The kernel retains native tool policy and execution. Use the agent's sandbox Workspace for filesystem writes and the host actuator for pointer actions.

Declare each route family in `MOUNTED`, provide its router and register it in the host's product gateway. Check duplicate mounts in host tests. Keep page redirects in the L3 shell. The authenticated plugin SDK stays with plugins. Existing HTTP paths and stored reviews need no migration.

`governance::learned_procedures` keeps finished runs per person and workspace in the durable workflow database (`learned_runs`, `learned_procedures`), files a draft once in that person's review queue and activates it only when they approve it, its identifier still matches its content and its trials pass. The backup of that database covers both tables.

`governance::agent_changes` stores the journal of agent runs (`action_recovery_runs`, `action_recovery_steps`, `action_recovery_files` in the durable workflow database). It follows the writes of a file back by digest, so that only bytes written by the run are replaced, and it replaces them with one rename. `recover_interrupted` runs when the application opens and takes back runs that were cut off. The lock file `agent_changes.lock` keeps a second application from touching live runs. The owner of a run sees it at `/api/agent/changes` and can undo, redo or settle it. The copies stay on this computer for 14 days or 50 runs, are part of a `.latticebrain` backup, and go as soon as a run was put back.

`governance::erasure` deletes what agent runs left behind when an administrator deletes the account or a workspace is archived. The host connects it to both routes. Files written into a workspace folder are not part of it, and neither are backups that were made before.

## File approval

`ReviewWorkspace` checks tenant and shared write access before opening the same isolated folder for agent and pack effects. HTTP text proposals supply an existence flag and SHA-256. The server verifies the base, computes a preview and limits the bytes read. Approval takes a file lock and a durable claim, then records the result before the final transition. A recorded result can be finalized without running the edit twice.
