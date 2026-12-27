import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const RED_TEAM = "cargo nextest run --no-fail-fast --no-tests=fail";
const REST = " -E 'not binary(red_team)'";

export function checkCoverage(workflow, metadata) {
  const members = new Set(metadata.workspace_members);
  const packages = metadata.packages.filter(pkg => members.has(pkg.id));
  if (!members.size || packages.length !== members.size) throw Error("Incomplete workspace metadata");
  const jobs = workflow.split(/^  (?=[\w-]+:\s*$)/m);
  for (const command of ["cargo nextest run --no-fail-fast", "cargo test --doc"]) {
    const expected = packages.filter(pkg => !command.endsWith("--doc") || pkg.targets.some(t => t.doctest));
    const remaining = new Set(expected.map(pkg => pkg.name));
    for (const name of ["rust-core", "rust-runtime"]) {
      const job = jobs.filter(block => block.startsWith(name + ":"));
      if (job.length !== 1 || !/^    runs-on: ubuntu-/m.test(job[0])) throw Error(`Missing Linux job ${name}`);
      const lines = job[0].split("\n").map(line => line.trim()).filter(line => line.startsWith(`${command} -p `));
      const list = lines.length === 1 ? lines[0].slice(command.length).replace(name === "rust-runtime" ? REST : "", "") : "";
      if (!/^( -p [\w-]+)+$/.test(list)) throw Error(`Expected one explicit ${command} package list in ${name}`);
      for (const pkg of list.split(" -p ").slice(1)) {
        if (!remaining.delete(pkg)) throw Error(`${command}: duplicate or unexpected package ${pkg} in ${name}`);
      }
    }
    if (remaining.size) throw Error(`${command}: missing ${[...remaining].join(", ")}`);
    console.log(`${command}: ${expected.length} packages covered once`);
  }
}

export const MACOS_PLATFORM_CRATES = ["lattice-sandbox", "lattice-computer", "lattice-desktop-macos", "lattice-sys", "lattice-ipc"];

export function checkMacos(workflow, metadata) {
  const known = new Set(metadata.packages.map(pkg => pkg.name));
  const jobs = workflow.split(/^  (?=[\w-]+:\s*$)/m);
  const job = jobs.filter(block => block.startsWith("rust-macos:"));
  if (job.length !== 1 || !/^    runs-on: macos-/m.test(job[0])) throw Error("Missing macOS job rust-macos");
  const command = "cargo nextest run --no-fail-fast";
  const lines = job[0].split("\n").map(line => line.trim().replace(/^(?:-\s*)?run:\s*/, "")).filter(line => line.startsWith(command));
  if (lines.length !== 1) throw Error(`Expected one ${command} line in rust-macos`);
  const listed = new Set(lines[0].split(" -p ").slice(1));
  for (const name of MACOS_PLATFORM_CRATES) {
    if (!known.has(name)) throw Error(`rust-macos names ${name}, which is not a workspace member`);
    if (!listed.has(name)) throw Error(`rust-macos must test ${name} on macOS`);
  }
  console.log(`rust-macos: ${MACOS_PLATFORM_CRATES.length} platform crates tested on macOS`);
}

export const RED_TEAM_CATEGORIES = ["prompt_injection", "forged_ui", "clipboard_leakage", "permission_escalation", "sql_escape", "path_escape"];

export function checkRedTeam(workflow, corpus) {
  const job = workflow.split(/^  (?=[\w-]+:\s*$)/m).filter(block => block.startsWith("rust-runtime:"));
  const command = RegExp(`^run: ${RED_TEAM}((?: -p [\\w-]+)+) -E 'binary\\(red_team\\)'$`);
  const list = step => step.split("\n").map(line => line.trim().match(command)?.[1]).find(Boolean);
  const steps = job.length === 1 ? job[0].split(/^      - /m).filter(list) : [];
  if (steps.length !== 1) throw Error("rust-runtime must run the red-team corpus in one step");
  if (/^\s*(?:if|continue-on-error):/m.test(steps[0])) throw Error("The red-team step may be neither skipped nor ignored");
  if (!` ${list(steps[0])} `.includes(" -p lattice-host ")) throw Error("The red-team step must test lattice-host");
  for (const category of RED_TEAM_CATEGORIES) {
    if (!corpus.cases.some(entry => entry.category === category)) throw Error(`The red-team corpus has no ${category} case`);
  }
  console.log(`red-team corpus v${corpus.version}: ${corpus.cases.length} cases block CI`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const metadata = execFileSync("cargo", ["metadata", "--no-deps", "--locked", "--format-version", "1",
    "--manifest-path", "rust/Cargo.toml"], { encoding: "utf8", maxBuffer: 8 << 20 });
  const workflow = readFileSync(".github/workflows/ci.yml", "utf8");
  checkCoverage(workflow, JSON.parse(metadata));
  checkMacos(workflow, JSON.parse(metadata));
  checkRedTeam(workflow, JSON.parse(readFileSync("rust/fixtures/redteam/corpus.json", "utf8")));
}
