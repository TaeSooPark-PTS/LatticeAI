#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";

export const MAX_ATTEMPT = 6;
export const WAIT_MINUTES = [5, 10, 20, 30, 30];

const bad = job => ["failure", "cancelled", "timed_out", "startup_failure", "action_required", "stale"].includes(job.conclusion);
const neverStarted = job => job.conclusion === "cancelled" && !job.runner_id && job.steps.length === 0;

export function decide({ run, jobs, messages, newest }) {
  if (run.status !== "completed") return { action: "wait" };
  if (run.conclusion === "success") return { action: "stop", reason: "the run is green" };
  const lost = jobs.filter(job => neverStarted(job)
    && messages(job.id).some(message => /not acquired by Runner/.test(message)));
  const others = jobs.filter(job => bad(job) && !lost.includes(job));
  if (others.length) return { action: "stop", reason: `not a missing runner: ${others.map(job => job.name).join(", ")}` };
  if (!lost.length) return { action: "stop", reason: "no job was left without a runner" };
  if (newest !== run.id) return { action: "stop", reason: "a newer run has taken over" };
  if (run.run_attempt >= MAX_ATTEMPT) {
    return { action: "give-up", reason: `no runner after ${run.run_attempt} attempts: ${lost.map(job => job.name).join(", ")}` };
  }
  return { action: "rerun", minutes: WAIT_MINUTES[run.run_attempt - 1], jobs: lost.map(job => job.name) };
}

export function look(repo, id, api) {
  const run = api(`repos/${repo}/actions/runs/${id}`);
  if (run.status !== "completed" || run.conclusion === "success") return { run, jobs: [], messages: () => [], newest: run.id };
  const page = api(`repos/${repo}/actions/runs/${id}/attempts/${run.run_attempt}/jobs?per_page=100`);
  if (page.total_count !== page.jobs.length) throw Error("Incomplete job list");
  const query = new URLSearchParams({ branch: run.head_branch, event: run.event, per_page: "100" });
  const runs = api(`repos/${repo}/actions/workflows/${run.workflow_id}/runs?${query}`).workflow_runs
    .filter(other => other.head_repository?.full_name === run.head_repository?.full_name);
  const newest = runs.sort((a, b) => b.run_number - a.run_number)[0]?.id;
  return { run, jobs: page.jobs, newest,
    messages: job => api(`repos/${repo}/check-runs/${job}/annotations`).map(note => note.message) };
}

export async function follow({ repo, id, api, rerun, pause, say }) {
  for (;;) {
    const next = decide(look(repo, id, api));
    if (next.action === "stop" || next.action === "give-up") {
      say(next.reason);
      return next.action;
    }
    if (next.action === "rerun") {
      say(`No runner for ${next.jobs.join(", ")}. Trying them again in ${next.minutes} minutes.`);
      await pause(next.minutes);
      if (decide(look(repo, id, api)).action !== "rerun") continue;
      rerun(`repos/${repo}/actions/runs/${id}/rerun-failed-jobs`);
    }
    await pause(2);
  }
}

async function main([id], env) {
  const repo = env.GITHUB_REPOSITORY;
  if (!/^\d+$/.test(id ?? "") || !/^[\w.-]+\/[\w.-]+$/.test(repo ?? "")) throw Error("usage: retry_lost_jobs.mjs <run id>, with GITHUB_REPOSITORY");
  const gh = (...args) => execFileSync("gh", ["api", ...args], { encoding: "utf8", maxBuffer: 16 << 20 });
  const end = await follow({ repo, id,
    api: endpoint => JSON.parse(gh(endpoint)),
    rerun: endpoint => gh("--method", "POST", endpoint),
    pause: minutes => sleep(minutes * 60_000),
    say: line => console.log(line) });
  if (end === "give-up") process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2), process.env).catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
