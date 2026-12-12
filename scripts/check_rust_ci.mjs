import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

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
      const lines = job[0].split("\n").map(line => line.trim()).filter(line => line.startsWith(command));
      if (lines.length !== 1 || !/^( -p [\w-]+)+$/.test(lines[0].slice(command.length))) {
        throw Error(`Expected one explicit ${command} package list in ${name}`);
      }
      for (const pkg of lines[0].split(" -p ").slice(1)) {
        if (!remaining.delete(pkg)) throw Error(`${command}: duplicate or unexpected package ${pkg} in ${name}`);
      }
    }
    if (remaining.size) throw Error(`${command}: missing ${[...remaining].join(", ")}`);
    console.log(`${command}: ${expected.length} packages covered once`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const metadata = execFileSync("cargo", ["metadata", "--no-deps", "--locked", "--format-version", "1",
    "--manifest-path", "rust/Cargo.toml"], { encoding: "utf8", maxBuffer: 8 << 20 });
  checkCoverage(readFileSync(".github/workflows/ci.yml", "utf8"), JSON.parse(metadata));
}
