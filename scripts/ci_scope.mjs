#!/usr/bin/env node
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export const PROVEN_CRATES = ["lattice-control-core", "lattice-chat", "lattice-agent"];

const CI = /^(\.github\/(workflows\/ci\.yml$|actions\/)|scripts\/(ci_scope|check_rust_ci|pack_cpp)\.mjs$)/;
const RUST_READS = "rust/|\\.cargo/|latticeai/|skills/|static/|datasets/|tests/fixtures/|frontend/public/quotes/|plugins/protocol/|plugins/tools/pack/src/bridge\\.rs$";
const WINDOWS = RegExp(`^(${RUST_READS}|src-tauri/windows/)`);
const MACOS = RegExp(`^(${RUST_READS}|src-tauri/|tests/(unit/|conftest\\.py$)|pyproject\\.toml$|requirements\\.txt$)`);
const RUST_SHARED = /^(rust\/(Cargo\.(toml|lock)$|\.cargo\/)|\.cargo\/)/;

export function crateClosure(crate, manifest) {
  const seen = new Set();
  const open = [crate];
  while (open.length) {
    const next = open.pop();
    if (seen.has(next)) continue;
    seen.add(next);
    open.push(...[...manifest(next).matchAll(/^(lattice-[\w-]+)\s*=/gm)].map(([, name]) => name));
  }
  return seen;
}

export function scope({ event, version, baseVersion, released, changed, manifest }) {
  const all = reason => ({ reason, full: true, windows: true, macos: true, proofs: true,
    ...Object.fromEntries(PROVEN_CRATES.map(crate => [crate, true])) });
  if (event !== "pull_request") return all(`a ${event} run checks everything`);
  if (!version || version !== baseVersion) return all("the version changes");
  if (released !== true) return all(`v${version} is not released yet, so merging this can release it`);
  if (!changed?.length) return all("the changed files are unknown");
  if (changed.some(file => CI.test(file))) return all("the CI itself changes");
  const crates = Object.fromEntries(PROVEN_CRATES.map(crate => {
    const closure = crateClosure(crate, manifest);
    return [crate, changed.some(file => RUST_SHARED.test(file) || closure.has(file.match(/^rust\/([^/]+)\//)?.[1]))];
  }));
  return { reason: "only what the changed files touch", full: false,
    windows: changed.some(file => WINDOWS.test(file)), macos: changed.some(file => MACOS.test(file)),
    proofs: Object.values(crates).includes(true), ...crates };
}

function main(env) {
  const git = (...args) => execFileSync("git", args, { encoding: "utf8" });
  const attempt = task => { try { return task(); } catch { return undefined; } };
  const version = JSON.parse(readFileSync("package.json", "utf8")).version;
  const tag = spawnSync("git", ["ls-remote", "--exit-code", "--tags", "origin", `refs/tags/v${version}`]);
  const found = scope({
    event: env.GITHUB_EVENT_NAME,
    version,
    baseVersion: attempt(() => JSON.parse(git("show", "HEAD^1:package.json")).version),
    released: tag.status === 0,
    changed: attempt(() => git("diff", "--no-renames", "--name-only", "HEAD^1", "HEAD").split("\n").filter(Boolean)),
    manifest: crate => readFileSync(`rust/${crate}/Cargo.toml`, "utf8"),
  });
  const lines = Object.entries(found).map(([key, value]) => `${key}=${value}`).join("\n");
  console.log(lines);
  if (env.GITHUB_OUTPUT) appendFileSync(env.GITHUB_OUTPUT, `${lines}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.env);
