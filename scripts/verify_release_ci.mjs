#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const requiredJobs = [
  "Tested tree & scope",
  "Frontend, extensions & docs",
  ...["3.11", "3.14"].map(v => `Test (Python ${v} on ubuntu-latest)`),
  "Build package",
  "Rust (lint & core crates)",
  "Rust (agent, platform, chat & host)",
  "Rust (macOS platform crates, Python & Tauri)",
  "C++ libraries for plugin packs",
  "Rust (plugin packs)",
  "Rust (plugin pack cases)",
  "Rust (model header fuzzing)",
  "Rust (Windows workspace tests)",
  "Linux desktop (x11, sway & gnome)",
  "JetBrains plugin & Firefox extension",
  "Formal models (TLA+)",
  "Formal proofs (Kani)",
  "Desktop shell (Linux GTK)",
  "Docker image build smoke",
  "Playwright visual smoke",
];

const isSha = value => typeof value === "string" && /^[a-f0-9]{40}$/.test(value);
const positive = value => Number.isSafeInteger(value) && value > 0;
const green = item => item.status === "completed" && item.conclusion === "success";
const merged = (pr, repo, sha) => positive(pr.number) && pr.merged_at && pr.merge_commit_sha === sha
  && pr.base.ref === "main" && pr.base.repo.full_name === repo && isSha(pr.head.sha);

function latest({ repo, sha, workflow, pr, runs, allowManual }) {
  if (!isSha(sha) || !positive(workflow.id) || workflow.path !== ".github/workflows/ci.yml"
    || (pr ? !merged(pr, repo, sha) : allowManual !== true)) throw Error("Invalid release context");
  const matches = runs.filter(run => run.event === (pr ? "pull_request" : "workflow_dispatch")
    && (pr ? (run.pull_requests.length === 0 || run.pull_requests.some(link => link.number === pr.number && link.head.sha === pr.head.sha
      && link.base.ref === "main")) : run.head_branch === "main"));
  const [run] = matches.sort((a, b) => b.run_number - a.run_number || b.run_attempt - a.run_attempt);
  if (!run || !positive(run.id) || !positive(run.run_attempt) || !positive(run.run_number)
    || run.workflow_id !== workflow.id || run.repository.full_name !== repo
    || run.head_repository.full_name !== (pr ? pr.head.repo.full_name : repo)
    || run.head_sha !== (pr ? pr.head.sha : sha) || !green(run)) throw Error("No successful latest CI run");
  return run;
}

export function verifyEvidence(evidence) {
  const { commit, sha, pr, jobs } = evidence;
  const run = latest(evidence);
  if (commit.sha !== sha || !isSha(commit.tree.sha)) throw Error("Missing release tree");
  const base = pr ? commit.parents[0]?.sha : "refs/heads/main";
  if (pr && !isSha(base)) throw Error("Missing merge base");
  const proof = `Checkout ${pr?.number ?? 0} ${run.head_sha} ${base} ${commit.tree.sha}`;
  const expected = new Set([...requiredJobs, proof]);
  const skipped = jobs.filter(job => job.conclusion === "skipped").map(job => job.name);
  if (skipped.length) throw Error(`A release needs the full CI, and this run skipped: ${skipped.join(", ")}`);
  for (const job of jobs) {
    if (!expected.delete(job.name) || job.run_id !== run.id || job.run_attempt !== run.run_attempt || !green(job)) {
      throw Error(`Unexpected or unsuccessful CI job: ${job.name}`);
    }
  }
  if (expected.size) throw Error(`Missing CI jobs: ${[...expected].join(", ")}`);
  return run.id;
}

function ghJson(endpoint) {
  return JSON.parse(execFileSync("gh", ["api", endpoint], { encoding: "utf8", maxBuffer: 8 << 20 }));
}

export function verifyRelease({ repo, sha, allowManual }, get = ghJson) {
  const api = path => get(`repos/${repo}/${path}`);
  const workflow = api("actions/workflows/ci.yml");
  const commit = api(`git/commits/${sha}`);
  const prs = api(`commits/${sha}/pulls?per_page=100`).filter(pr => merged(pr, repo, sha));
  if (allowManual) prs.push(null);
  const errors = [];
  for (const pr of prs) {
    const head = pr ? pr.head.sha : sha;
    const event = pr ? "pull_request" : "workflow_dispatch";
    const response = api(`actions/workflows/ci.yml/runs?head_sha=${head}&event=${event}&per_page=100`);
    const evidence = { repo, sha, allowManual, workflow, commit, pr, runs: response.workflow_runs };
    if (response.total_count !== evidence.runs.length) throw Error("Incomplete CI run list");
    try {
      const run = latest(evidence);
      const page = api(`actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`);
      if (page.total_count !== page.jobs.length) throw Error("Incomplete job list");
      return verifyEvidence({ ...evidence, jobs: page.jobs });
    } catch (error) {
      errors.push(error.message);
    }
  }
  throw Error(`No verified CI evidence for ${sha}: ${errors.join(", ")}`);
}

function main([sha, ...flags], env) {
  if (!isSha(sha) || flags.length > 1 || (flags.length && flags[0] !== "--allow-manual")) {
    throw Error("usage: node scripts/verify_release_ci.mjs <sha> [--allow-manual]");
  }
  const repo = env.GITHUB_REPOSITORY;
  if (!repo && !env.CI && !env.GITHUB_ACTIONS) return console.log("Local mode, CI unverified");
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) throw Error("Missing or invalid GITHUB_REPOSITORY");
  const id = verifyRelease({ repo, sha, allowManual: flags.length === 1 });
  console.log(`Verified CI run ${id} for ${sha}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2), process.env);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
