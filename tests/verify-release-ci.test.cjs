const test = require("node:test");
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");

const repo = "org/app";
const sha = "a".repeat(40);
const tree = "b".repeat(40);
const head = "c".repeat(40);
const base = "d".repeat(40);
const repository = { full_name: repo };
const success = { status: "completed", conclusion: "success" };

function fixture(names, manual = false) {
  const pr = { number: 3, merged_at: "2026-01-01", merge_commit_sha: sha,
    base: { ref: "main", repo: repository }, head: { sha: head, repo: repository } };
  const run = { ...success, id: 9, run_number: 8, run_attempt: 2, workflow_id: 7, repository,
    head_repository: repository, head_sha: manual ? sha : head, head_branch: manual ? "main" : "topic",
    event: manual ? "workflow_dispatch" : "pull_request", pull_requests: [pr] };
  const proof = `Checkout ${manual ? 0 : 3} ${run.head_sha} ${manual ? "refs/heads/main" : base} ${tree}`;
  const jobs = [...names, proof].map(name => ({ ...success, name, run_id: 9, run_attempt: 2 }));
  return { repo, sha, commit: { sha, parents: [{ sha: base }], tree: { sha: tree } }, workflow: { id: 7, path: ".github/workflows/ci.yml" },
    pr: manual ? null : pr, runs: [run], jobs };
}

test("squash merge requires the actual checkout tree and a complete successful latest attempt", async () => {
  const { verifyEvidence, requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  assert.equal(verifyEvidence(fixture(requiredJobs)), 9);
  for (const change of [
    f => f.commit.tree.sha = head,
    f => f.commit.parents[0].sha = head,
    f => f.pr.merge_commit_sha = head,
    f => f.runs[0].pull_requests = [{ number: 4 }],
    f => f.runs[0].head_sha = sha,
    f => f.runs[0].repository = { full_name: "other/repo" },
    f => f.runs[0].workflow_id++,
    f => f.pr.base.ref = "other",
    f => f.jobs.shift(),
    f => f.jobs.pop(),
    f => f.jobs[0].conclusion = "skipped",
    f => f.jobs[0].run_attempt--,
    f => f.runs.push({ ...f.runs[0], run_number: 10, id: 11, conclusion: "failure" }),
  ]) {
    const f = fixture(requiredJobs);
    change(f);
    assert.throws(() => verifyEvidence(f), String(change));
  }
});

test("a run that left out platform or proof jobs cannot release, and says which", async () => {
  const { verifyEvidence, requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  const f = fixture(requiredJobs);
  for (const name of ["Rust (Windows workspace tests)", "Formal proofs (Kani)"]) {
    f.jobs.find(job => job.name === name).conclusion = "skipped";
  }
  assert.throws(() => verifyEvidence(f), /needs the full CI.*Windows workspace tests.*Kani/);
});

test("jobs tried again in the same run count, and one left behind by an older attempt does not", async () => {
  const { verifyEvidence, requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  const f = fixture(requiredJobs);
  f.runs[0].run_attempt = 3;
  f.jobs.forEach(job => { job.run_attempt = 3; });
  assert.equal(verifyEvidence(f), 9);
  f.jobs[4].run_attempt = 2;
  assert.throws(() => verifyEvidence(f), /Unexpected or unsuccessful/);
});

test("manual CI needs explicit permission, exact SHA and main", async () => {
  const { verifyEvidence, requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  const f = fixture(requiredJobs, true);
  assert.throws(() => verifyEvidence(f));
  f.allowManual = true;
  assert.equal(verifyEvidence(f), 9);
  f.runs[0].head_branch = "other";
  assert.throws(() => verifyEvidence(f));
  f.runs[0].head_branch = "main";
  f.runs[0].head_sha = head;
  assert.throws(() => verifyEvidence(f));
});

test("missing CI context, unknown flags and unavailable evidence fail closed", async () => {
  for (const args of [[], ["--allow-manual"], ["--allow-manual", "--allow-manual"], ["--force"]]) {
    const child = spawnSync(process.execPath, ["scripts/verify_release_ci.mjs", sha, ...args],
      { env: { CI: "true" }, encoding: "utf8" });
    assert.equal(child.status, 1);
    assert.match(child.stderr, args[0] === "--force" || args.length > 1 ? /usage/ : /GITHUB_REPOSITORY/);
  }
  const { verifyRelease } = await import("../scripts/verify_release_ci.mjs");
  assert.throws(() => verifyRelease({ repo, sha }, () => { throw Error("offline"); }), /offline/);
});

test("GitHub adapter binds evidence to the latest attempt endpoint and rejects incomplete results", async () => {
  const { verifyRelease, requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  const f = fixture(requiredJobs);
  const old = { ...f.runs[0], run_attempt: 1, conclusion: "failure" };
  const responses = new Map([
    ["actions/workflows/ci.yml", f.workflow],
    [`git/commits/${sha}`, f.commit],
    [`commits/${sha}/pulls?per_page=100`, [f.pr]],
    [`actions/workflows/ci.yml/runs?head_sha=${head}&event=pull_request&per_page=100`,
      { total_count: 2, workflow_runs: [old, ...f.runs] }],
    ["actions/runs/9/attempts/2/jobs?per_page=100", { total_count: f.jobs.length, jobs: f.jobs }],
  ]);
  const get = endpoint => responses.get(endpoint.slice(`repos/${repo}/`.length));
  assert.equal(verifyRelease({ repo, sha }, get), 9);
  f.jobs.pop();
  assert.throws(() => verifyRelease({ repo, sha }, get), /Incomplete job list/);
});
