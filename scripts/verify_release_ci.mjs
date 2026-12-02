#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import process from "node:process";

const sha = process.argv[2];
if (!sha) {
  console.error("usage: node scripts/verify_release_ci.mjs <sha> [--allow-manual]");
  process.exit(1);
}

const repo = process.env.GITHUB_REPOSITORY || "";
if (!repo) {
  console.log(`verify_release_ci: local mode for ${sha}`);
  process.exit(0);
}

function ghJson(endpoint) {
  const out = execFileSync("gh", ["api", endpoint], { encoding: "utf8" });
  return JSON.parse(out);
}

const runs = ghJson(`repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${sha}&per_page=20`);
const direct = (runs.workflow_runs || []).find((run) => run.conclusion === "success");
if (direct) {
  console.log(`verify_release_ci: verified green CI run ${direct.id} for ${sha}`);
  process.exit(0);
}

const prs = ghJson(`repos/${repo}/commits/${sha}/pulls`);
for (const pr of prs || []) {
  const prRuns = ghJson(`repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${pr.head.sha}&per_page=20`);
  const ok = (prRuns.workflow_runs || []).find((run) => run.conclusion === "success");
  if (ok) {
    console.log(`verify_release_ci: verified green PR #${pr.number} CI run ${ok.id} for ${sha}`);
    process.exit(0);
  }
}

console.error(`verify_release_ci: no green CI run found for ${sha}`);
process.exit(1);
