[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./WORKFLOW_DESIGNER.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/WORKFLOW_DESIGNER.md)

# Lattice AI Workflow Designer

A workflow is a small directed graph of typed nodes. It starts at one `trigger` node and
goes from node to node. You can create, check, run, inspect, export and import workflows.

The code is in
[`governance/workflow_designer`](../rust/lattice-platform-agent/src/governance/workflow_designer):
`definition.rs` checks and exports definitions, `durable_runs.rs` drives a run,
`executor.rs` and `executor_steps.rs` do the steps, and `handlers.rs` holds the routes.
Definitions and the run list are in the workspace file. The format version of an export
is `2.2.0`.

## Node types

| Type | What happens in a run |
| --- | --- |
| `trigger` | Passes on to `next`. A workflow has exactly one. |
| `tool` | Runs the named tool through the tool policy of the caller. |
| `condition` | Compares a value and follows `true` or `false`. |
| `output` | Records `config.value`. With `review_queue: true`, or when the text contains "review", it also writes a notice to the workspace timeline. |
| `agent`, `skill`, `plugin` | Not carried out by a run. The step gets the status `manual` and the run ends as `partial`. An automation uses the prompt of the `agent` node, as described below. |

A node has an `id`, a `type`, an optional `name`, a `config` and a `next` with the id of
the following node. `null` ends the path.

```json
{
  "id": "n1",
  "type": "tool",
  "name": "Read the report",
  "config": { "tool": "read_file", "args": { "path": "report.md" } },
  "next": "n2"
}
```

A `condition` has `branches` in place of `next`:

```json
{
  "id": "check",
  "type": "condition",
  "config": { "left": "count", "op": ">", "right": 0 },
  "branches": { "true": "notify", "false": "output" }
}
```

`left` names an input of the run or the id of an earlier node. If there is no such value,
`config.left_value` is used. The operators are `==`, `!=`, `>`, `<`, `>=`, `<=`,
`contains` and `truthy`, which is the default. Nothing is evaluated as code. An unknown
name or operator, or two values that cannot be compared, gives `false`.

## Checks

A definition is refused with status 400 and the list `validation_errors` when:

- it has no nodes, or two nodes have the same id, or a node has no id,
- it has no trigger or more than one,
- a node has an unknown type,
- `next` or a branch names a node that does not exist,
- a condition has no `branches`,
- a `brain_event` trigger has an invalid `owner_scope`, `source_types` or `title_contains`.

A workflow from before version 2.0 that has only `steps` stays readable. Give it `nodes`
before you check, export or import it.

## Runs

`POST /workflows/api/definitions/{id}/run` takes `{"inputs": {...}}`. The answer holds the
accepted `run`, `events_url` for its progress and `stop_url`.

- The definition and the inputs are kept with the run. Each step is stored before and
  after it runs. A finished step has a receipt and is not done again after a restart.
- A step with `"requires_approval": true` in its `config` waits for the owner.
- Inputs are added to the arguments of a tool where the arguments do not name them.
- A path that leads back to a step that already ran ends there, so a loop cannot run on.
- A step that fails ends the run.

| Status | Meaning |
| --- | --- |
| `queued`, `running`, `cancelling` | Accepted, at work, or stopping after the current step |
| `awaiting_approval` | Waits for the owner |
| `ok` | Every step was carried out |
| `partial` | At least one step has to be done by a person |
| `failed`, `cancelled` | A step failed, or a person stopped the run |
| `needs_review` | The result of a step or a checkpoint is not certain |

### Tools

A `tool` node really runs its tool. The host applies the same tool policy as for the
agent, for the account and workspace that started the run. A tool that is refused makes
the step fail. A tool without a native executor gives the status `manual`.

## Automations

A trigger with `"trigger": "interval"` and `interval_seconds` of at least 60, or with
`"trigger": "brain_event"`, runs without a person once it is enabled. Such a run **only
prepares a draft for review**. It calls no model and no tool. It writes the prompt of the
`agent` node and the event into a review item, and a person decides what happens next. A
workflow that has nodes other than `trigger`, `agent` and `output` does not run on its
own.

A `brain_event` starts when something new is stored in the same workspace. Content that
was stored before does not start one. `owner_scope` is `self` or `workspace`, and
`source_types` and `title_contains` narrow the choice.

The app offers three recipes: a daily digest, a weekly project review and a follow-up
radar. A recipe is installed as a disabled draft unless you enable it. Installing it
again returns the existing workflow and keeps your changes.

## Who sees what

- In the personal workspace, a workflow belongs to the account that created it. Another
  account does not see it and cannot open, change or run it by its id. A workflow
  without a recorded owner stays visible to all accounts of the computer.
- In an organization workspace, its members see the workflows. Creating, changing,
  importing and running them needs the right to write.
- The details of a run are for its owner. Administrators of the workspace see its status
  and can cancel it.

## HTTP API

| Method | Path | Use |
| --- | --- | --- |
| `GET` | `/workflows/api/definitions` | List, with `?q=` to search |
| `POST` | `/workflows/api/definitions` | Create from `name`, `nodes`, `metadata` |
| `GET`, `PATCH` | `/workflows/api/definitions/{id}` | Read or change one |
| `POST` | `/workflows/api/validate` | Check without storing: `{"ok": true, "errors": []}` |
| `POST` | `/workflows/api/definitions/{id}/run` | Start a run |
| `GET` | `/workflows/api/definitions/{id}/runs` | Runs of one workflow, `?limit=` from 1 to 300, 50 if left out |
| `GET` | `/workflows/api/runs` | Runs of the workspace, with the same limit |
| `GET` | `/workflows/api/runs/{run_id}/replay` | What happened, step by step |
| `GET` | `/workflows/api/runs/{run_id}/stream` | Progress as server-sent events |
| `GET` | `/workflows/api/runs/{run_id}/inspect`, `/trace`, `/proof` | Details, export and proof of a run |
| `POST` | `/workflows/api/runs/{run_id}/stop`, `/resume` | Stop or go on |
| `POST` | `/workflows/api/runs/{run_id}/steps/{step_id}/approve`, `/retry` | Decide on one step |
| `GET` | `/workflows/api/triggers` | Enabled automations and their next time |
| `GET` | `/workflows/api/automation/recipes` | The recipes |
| `POST` | `/workflows/api/automation/recipes/{recipe_id}` | Install one, with `{"enabled": true}` to turn it on |
| `GET` | `/workflows/api/export/{id}` | The definition as JSON |
| `POST` | `/workflows/api/import` | Create a workflow from `{"data": {...}}` |

`GET /workflows` opens the screen in the app. An export holds `lattice_workflow_export`,
`name`, `nodes` and `metadata`, without runs or workspace. An import gets a new id and
`metadata.imported` is `true`.

## Durable run inspector

The workflow run inspector is available from Act run history and definition history. New designer runs retain the definition and inputs used at launch and checkpoint each step under the run ID. A receipt lets the executor reuse the completed step outcome on recovery. If a mutation was in progress and no receipt survived, the run requires review.

The run owner can request and consume a one-time approval challenge for the current step. The owner can also retry a failed step up to three times when the executor can safely repeat it. Workspace admins can inspect, export, and cancel runs in their workspace. Cancellation waits for an in-flight step to reach its consistency boundary before preventing further work. Older runs with a recorded owner remain available as read-only history.

Use `GET /workflows/api/runs/{run_id}/inspect` to read the current run and `GET /workflows/api/runs/{run_id}/trace` to export `lattice.workflow.trace.v2`. The exported trace includes step status, timing, attempt and receipt counts, and Brain references visible to the caller.

## Handing a run to another agent

A run that is pending, failed or waiting for an approval can go to another registered agent. The owner of the run does this in the run details, or an agent does it over HTTP with the owner's session.

| Method | Path | Body | Result |
| --- | --- | --- | --- |
| `POST` | `/workflows/api/runs/{run_id}/handoff` | `{"to_agent": "agent:executor"}` | A `lattice.workflow.handoff.v1` checkpoint for that agent |
| `POST` | `/workflows/api/handoffs/accept` | `{"agent": "agent:executor", "handoff": {...}}` | The finished and the remaining steps. A pending run goes on |

The checksum shows that a checkpoint was not damaged. It does not show who wrote it, so the receiver also compares every statement with the record of the run. A refusal has status 409 and a `code`:

- `tampered`: the checksum does not fit.
- `incomplete`: finished steps are missing. `steps` names them.
- `diverged`: a step is called finished without a receipt in the run.
- `forged`: something else differs from the record.
- `not_issued`: the run did not give out this checkpoint, or gave out a newer one.
- `already_accepted`, `wrong_receiver`, `wrong_workflow`, `wrong_schema`: the checkpoint was used before, or belongs elsewhere.
- `agent_unfit`: a planner, researcher or reviewer can only read and cannot take steps that change something.

Accepting a run approves nothing. Steps that need an approval still wait for the owner.
