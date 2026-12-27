[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./PLUGIN_SDK.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/PLUGIN_SDK.md)

# Lattice AI Plugin SDK

A plugin is a directory with a `plugin.json` manifest. The manifest names the plugin,
the permissions it asks for and what it offers. The host reads the manifests, checks
them and lists them.

> **The host does not run plugins.** `POST /plugins/install` refuses every plugin with
> status 400 and `POST /plugins/execute` answers 501 `unsupported`. To add an ability
> with code, write a **pack**. Packs run in a sandbox, are signed, and start only after
> an administrator agreed to their rights. [PACKS.md](../plugins/PACKS.md) describes them.

The code is in
[`plugins.rs`](../rust/lattice-platform-agent/src/toolsurface/plugins.rs). The SDK
version is `2.2.0` and is separate from the version of the application.

## Where plugins are found

The host looks for `<directory>/<plugin>/plugin.json` in `LATTICEAI_PLUGINS_DIR`, or in
`plugins` inside the data directory when that variable is not set. It reads the
directory again on each request, so a new manifest shows without a restart.

## The `plugin.json` manifest

| Field | Type | Required | Notes |
| --- | --- | --- | --- |
| `id` | string | yes | Lowercase letters, digits, `-` or `_`, 2–64 characters, starting with a letter or digit. Use the same name for the directory. |
| `name` | string | no | The name people see. Falls back to `id`. |
| `version` | string | yes | Semantic version such as `1.0.0`. |
| `description`, `author`, `homepage` | string | no | Shown in the catalog. |
| `lattice_version` | string | no | The lowest SDK version the plugin needs, as `"2.2.0"` or `">=2.2.0"`. Empty means any. |
| `permissions` | string[] | no | Names from the list below. An unknown name makes the manifest invalid. |
| `provides` | object | no | Lists of names under `skills`, `tools`, `workflows` or `actions`. Another key makes the manifest invalid. |
| `entrypoint` | string | no | Reserved. Nothing reads it. |

```json
{
  "id": "hello-world",
  "name": "Hello World",
  "version": "1.0.0",
  "description": "Bundles a skill, a workflow template and a greet action.",
  "author": "Lattice AI",
  "lattice_version": "2.0.0",
  "permissions": ["read_workspace", "run_skills"],
  "provides": {
    "skills": ["hello_skill"],
    "workflows": ["hello-workflow"],
    "actions": ["greet"]
  }
}
```

A manifest with one mistake is invalid as a whole. The catalog lists it under `invalid`
with every mistake that was found.

### Permissions

| Permission | What the plugin says it needs |
| --- | --- |
| `read_workspace` | Reading the workspace |
| `write_workspace` | Changing the workspace |
| `read_graph` | Reading the knowledge graph |
| `write_graph` | Writing to the knowledge graph |
| `run_tools` | Calling tools |
| `run_skills` | Calling skills |
| `run_workflows` | Running workflows |
| `run_agents` | Running agents |
| `network` | Outside network connections |
| `manage_memory` | Reading and writing lasting memory |

These are declarations. They grant nothing, because no plugin code runs.

### Version compatibility

The major version must be the same, and the SDK version of the host must not be lower
than `lattice_version`. With SDK `2.2.0`:

| `lattice_version` | Compatible |
| --- | --- |
| empty, `2.0.0`, `>=2.0.0`, `2.2.0` | yes |
| `2.3.0` | no, the host is older |
| `1.0.0`, `3.0.0` | no, another major version |

An incompatible plugin counts as invalid.

## HTTP API

All routes need a signed-in user when sign-in is on. The routes marked *admin* need an
administrator.

| Method | Path | Result |
| --- | --- | --- |
| `GET` | `/plugins/registry` | `sdk_version`, the known `permissions` and `provides`, the valid `plugins` with their state, the `invalid` ones, `plugins_dir` and `total` |
| `GET` | `/plugins/registry/{plugin_id}` | The manifest and the stored state. 404 when there is no valid plugin of that name |
| `POST` | `/plugins/validate` | Checks `{"manifest": {...}}` without storing it. Returns `ok`, `errors` and `manifest` |
| `POST` | `/plugins/enable`, `/plugins/disable` | *Admin.* Stores the state for `{"plugin_id": "..."}` |
| `POST` | `/plugins/uninstall` | *Admin.* Marks the plugin as not installed and not enabled. The files stay |
| `POST` | `/plugins/install` | *Admin.* Always refused with 400 |
| `POST` | `/plugins/execute` | Always 501 `unsupported` |
| `GET` | `/plugins/sdk` | Redirects to `/app#/marketplace` |

The stored state is in `plugin_registry` of the workspace file. Enabling a plugin only
changes that state.

## Examples in the repository

- [`plugins/hello-world`](../plugins/hello-world/plugin.json) names a skill, a workflow
  template and an action.
- [`plugins/git-insights`](../plugins/git-insights/plugin.json) names read-only git tools
  and uses the `>=` form of `lattice_version`.

## Checklist

1. Create `<plugins directory>/<id>/plugin.json` with `id` and `version`.
2. Name only the permissions the plugin needs.
3. Check it with `POST /plugins/validate`.
4. Open `/plugins/registry` and look for it under `plugins`.
5. If it needs code, write a [pack](../plugins/PACKS.md).
