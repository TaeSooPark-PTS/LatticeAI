# Lattice AI Plugins

This directory holds two example **plugins** and the **packs**. A plugin is a folder
with a `plugin.json` manifest. The Lattice AI server checks and lists the manifests in
its plugins directory. It does not run plugins.

See [`docs/PLUGIN_SDK.md`](../docs/PLUGIN_SDK.md) for the manifest, the permissions and
the routes.

Abilities with code of their own are **packs**: sandboxed WebAssembly components
and native programs in `wasm/` and `native/`. [`PACKS.md`](PACKS.md) describes
the contract and how to write one. The Library offers the signed packs of a
build, and a pack runs only after an admin agreed to its rights.

## Bundled examples

| Plugin | What it shows |
| --- | --- |
| `hello-world` | Naming a skill, a workflow template and an action |
| `git-insights` | Asking for `run_tools` and naming read-only git tools |

## Minimal manifest

```json
{
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "description": "What it does.",
  "lattice_version": ">=2.0.0",
  "permissions": ["read_workspace"],
  "provides": { "skills": [], "tools": [], "workflows": [], "actions": [] }
}
```

Permissions must come from the list in the SDK document. An unknown name makes the
manifest invalid.
