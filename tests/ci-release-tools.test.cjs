const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const manifests = {
  "lattice-control-core": "[dependencies]\nlattice-harness-api = { workspace = true }",
  "lattice-chat": "[dependencies]\nlattice-agent = { workspace = true }\nserde = \"1\"",
  "lattice-agent": "[dependencies]\nlattice-control-core = { workspace = true }\nlattice-text = { workspace = true }",
  "lattice-harness-api": "", "lattice-text": "",
};
const pull = changed => ({ event: "pull_request", version: "1.2.3", baseVersion: "1.2.3", released: true, changed,
  manifest: crate => manifests[crate] });

test("a change that can be released, or that nobody can judge, is checked in full", async () => {
  const { scope } = await import("../scripts/ci_scope.mjs");
  const base = pull(["docs/README.md"]);
  assert.equal(scope(base).full, false);
  for (const change of [{ event: "workflow_dispatch" }, { baseVersion: "1.2.2" }, { baseVersion: undefined }, { released: false },
    { changed: undefined }, { changed: [] }, { changed: [".github/workflows/ci.yml"] }, { changed: ["scripts/ci_scope.mjs"] },
    { changed: [".github/actions/setup-cpp/action.yml"] }]) {
    const found = scope({ ...base, ...change });
    for (const key of ["full", "windows", "macos", "proofs", "lattice-chat", "lattice-agent", "lattice-control-core"]) {
      assert.equal(found[key], true, `${JSON.stringify(change)} ${key}`);
    }
  }
});

test("platform and proof jobs follow the files they read", async () => {
  const { scope } = await import("../scripts/ci_scope.mjs");
  const jobs = file => {
    const found = scope(pull([file]));
    return ["windows", "macos", "lattice-control-core", "lattice-chat", "lattice-agent"].filter(key => found[key]).join(" ");
  };
  assert.equal(jobs("docs/README.md"), "");
  assert.equal(jobs("frontend/src/App.tsx"), "");
  assert.equal(jobs("plugins/native/smt-z3/pack/src/lib.rs"), "");
  assert.equal(jobs("src-tauri/src/main.rs"), "macos");
  assert.equal(jobs("src-tauri/windows/network-rule.wxs"), "windows macos");
  assert.equal(jobs("latticeai/worker_app.py"), "windows macos");
  assert.equal(jobs("plugins/protocol/src/lib.rs"), "windows macos");
  assert.equal(jobs("rust/lattice-host/src/main.rs"), "windows macos");
  assert.equal(jobs("rust/lattice-text/src/lib.rs"), "windows macos lattice-chat lattice-agent");
  assert.equal(jobs("rust/lattice-harness-api/src/lib.rs"), "windows macos lattice-control-core lattice-chat lattice-agent");
  assert.equal(jobs("rust/Cargo.lock"), "windows macos lattice-control-core lattice-chat lattice-agent");
});

test("every file outside rust that Rust tests build in starts the Windows and macOS jobs", async () => {
  const { scope } = await import("../scripts/ci_scope.mjs");
  const walk = folder => fs.readdirSync(folder, { withFileTypes: true }).flatMap(entry => entry.name === "target" ? []
    : entry.isDirectory() ? walk(path.join(folder, entry.name)) : entry.name.endsWith(".rs") ? [path.join(folder, entry.name)] : []);
  const outside = walk("rust").flatMap(file => [...fs.readFileSync(file, "utf8").matchAll(/include_(?:str|bytes)!\(\s*"([^"]+)"/g)]
    .map(([, link]) => path.posix.join(path.posix.dirname(file.split(path.sep).join("/")), link))).filter(file => !file.startsWith("rust/"));
  assert.ok(outside.length > 0);
  for (const file of new Set(outside)) {
    const found = scope(pull([file]));
    assert.ok(found.windows && found.macos, file);
  }
});

const lostNote = "The job was not acquired by Runner of type hosted even after multiple attempts";
function situation(jobs, run = {}) {
  const list = jobs.map((job, index) => ({ id: index + 1, name: `job ${index + 1}`, conclusion: "success", runner_id: 7, steps: [{}], ...job }));
  return { run: { id: 9, status: "completed", conclusion: "cancelled", run_attempt: 1, ...run }, newest: 9, jobs: list,
    messages: id => list[id - 1].notes ?? [] };
}
const lost = { conclusion: "cancelled", runner_id: 0, steps: [], notes: [lostNote] };
const waiting = { conclusion: "skipped", runner_id: 0, steps: [] };

test("only jobs that no runner took are tried again, a limited number of times", async () => {
  const { decide, MAX_ATTEMPT, WAIT_MINUTES } = await import("../scripts/retry_lost_jobs.mjs");
  assert.equal(WAIT_MINUTES.length, MAX_ATTEMPT - 1);
  assert.deepEqual(decide(situation([{}, lost, waiting])), { action: "rerun", minutes: WAIT_MINUTES[0], jobs: ["job 2"] });
  assert.equal(decide(situation([{}, lost], { run_attempt: MAX_ATTEMPT - 1 })).minutes, WAIT_MINUTES.at(-1));
  assert.equal(decide(situation([{}, lost], { run_attempt: MAX_ATTEMPT })).action, "give-up");
  assert.equal(decide({ ...situation([lost]), newest: 10 }).action, "stop");
  assert.equal(decide(situation([{}, lost], { status: "queued" })).action, "wait");
  for (const other of [{ conclusion: "failure" }, { conclusion: "timed_out" }, { ...lost, notes: ["The run was canceled by @someone."] },
    { ...lost, notes: [] }, { conclusion: "cancelled", notes: [lostNote] }]) {
    assert.equal(decide(situation([{}, lost, other])).action, "stop", JSON.stringify(other));
    assert.equal(decide(situation([{}, other])).action, "stop", JSON.stringify(other));
  }
});

test("following a run waits, looks again before it reruns and ends when the run is green", async () => {
  const { follow, WAIT_MINUTES } = await import("../scripts/retry_lost_jobs.mjs");
  const play = async states => {
    const calls = [];
    let step = 0;
    const now = () => states[Math.min(step, states.length - 1)];
    const api = endpoint => {
      if (/\/runs\/9$/.test(endpoint)) return { workflow_id: 1, head_branch: "topic", event: "pull_request", ...now().run };
      if (/\/jobs\?/.test(endpoint)) return { total_count: now().jobs.length, jobs: now().jobs };
      if (/\/workflows\/1\/runs\?/.test(endpoint)) return { workflow_runs: [{ id: 9, run_number: 1 }, { id: 8, run_number: 0 }] };
      return now().messages(Number(endpoint.match(/check-runs\/(\d+)/)[1])).map(message => ({ message }));
    };
    const end = await follow({ repo: "org/app", id: "9", api, say: () => {}, rerun: endpoint => { calls.push(endpoint); step += 1; },
      pause: async minutes => { calls.push(minutes); if (minutes === 2) step += 1; } });
    return { end, calls };
  };
  const again = "repos/org/app/actions/runs/9/rerun-failed-jobs";
  const running = situation([{}], { status: "in_progress", conclusion: null, run_attempt: 2 });
  assert.deepEqual(await play([situation([{}, lost]), running, situation([{}, {}], { conclusion: "success", run_attempt: 2 })]),
    { end: "stop", calls: [WAIT_MINUTES[0], again, 2] });
  assert.deepEqual(await play([situation([{}, lost]), situation([{}, { conclusion: "failure" }], { conclusion: "failure", run_attempt: 2 })]),
    { end: "stop", calls: [WAIT_MINUTES[0], again, 2] });
});

test("the retry covers the pull request and release workflows and runs only code of the main branch", () => {
  const source = fs.readFileSync(".github/workflows/retry-lost-jobs.yml", "utf8");
  const covered = source.match(/workflows: \[(.+)\]/)[1].split(", ");
  for (const file of ["ci", "e2e-sidecar", "release", "publish"]) {
    assert.ok(covered.includes(fs.readFileSync(`.github/workflows/${file}.yml`, "utf8").match(/^name: (.+)$/m)[1]), file);
  }
  assert.match(source, /ref: \$\{\{ github\.event\.repository\.default_branch \}\}/);
  assert.doesNotMatch(source, /head_sha|head_branch|secrets\./);
});

test("a failed or lost platform build cannot stop its sister build", () => {
  const release = fs.readFileSync(".github/workflows/release.yml", "utf8");
  assert.equal(release.match(/^ {4}strategy:$/gm).length, release.match(/^ {4}strategy:\n {6}fail-fast: false$/gm).length);
});

test("the release tag comes after every build", () => {
  const jobs = fs.readFileSync(".github/workflows/release.yml", "utf8").split("\njobs:\n")[1].split(/^ {2}(?=[\w-]+:\s*$)/m).filter(Boolean);
  const byName = Object.fromEntries(jobs.map(job => [job.split(":")[0], job]));
  const tagging = Object.keys(byName).filter(name => /git tag |git push /.test(byName[name]));
  assert.deepEqual(tagging, ["github-release"]);
  const needs = name => [...(byName[name].match(/^ {4}needs: \[?([^\]\n]+)/m)?.[1].split(", ") ?? [])];
  const before = new Set();
  const open = needs("github-release");
  while (open.length) { const name = open.pop(); if (!before.has(name)) { before.add(name); open.push(...needs(name)); } }
  for (const name of Object.keys(byName)) if (!["github-release", "cd"].includes(name)) assert.ok(before.has(name), name);
  assert.match(byName["verify-ci"], /contents: read/);
  const steps = byName["github-release"];
  assert.ok(steps.indexOf("--assemble-sha256sums") < steps.indexOf("git tag ") && steps.indexOf("git push ") < steps.indexOf("stage_release_assets.mjs upload"));
});

test("release notes link to the tag with full addresses", async t => {
  const { absoluteLinks } = await import("../scripts/release_notes.mjs");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "notes-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  for (const file of ["docs/CHANGELOG.md", "docs/images/a b.png", "docs/images/a.png", "plugins/x"]) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), "");
  }
  const place = { repo: "org/app", tag: "v1.2.3", file: "docs/releases/N.md", root };
  const go = text => absoluteLinks(text, place);
  const at = "https://github.com/org/app";
  assert.equal(go("[c](../CHANGELOG.md#top)"), `[c](${at}/blob/v1.2.3/docs/CHANGELOG.md#top)`);
  assert.equal(go("[![p](../images/a.png)](../../plugins)"), `[![p](${at}/raw/v1.2.3/docs/images/a.png)](${at}/tree/v1.2.3/plugins)`);
  assert.equal(go("![p](../images/a%20b.png \"t\")"), `![p](${at}/raw/v1.2.3/docs/images/a%20b.png "t")`);
  assert.equal(go('<img src="../images/a.png">\n[r]: ../CHANGELOG.md'), `<img src="${at}/raw/v1.2.3/docs/images/a.png">\n[r]: ${at}/blob/v1.2.3/docs/CHANGELOG.md`);
  assert.equal(go("[`c`](../CHANGELOG.md)"), `[\`c\`](${at}/blob/v1.2.3/docs/CHANGELOG.md)`);
  for (const same of ["[a](https://x.y/z.md)", "[a](#top)", "[a](mailto:a@b.c)", "`[a](gone.md)`", "```\n[a](gone.md)\n```"]) assert.equal(go(same), same);
  assert.throws(() => go("[a](gone.md)"), /does not exist/);
  assert.throws(() => go("[a](../../../etc)"), /does not exist/);
  const file = `docs/releases/RELEASE_NOTES_v${require("../package.json").version}.md`;
  const live = absoluteLinks(fs.readFileSync(file, "utf8"), { repo: "org/app", tag: "v0.0.0", file });
  for (const [, link] of live.matchAll(/\]\(([^)\s]+)/g)) assert.match(link, /^(https:|#)/);
});

test("the shared C++ libraries are named by all that makes them and link like the build itself", async () => {
  const { buildProfiles, cacheKey, linkFacts, lockedSources, overrideConfig } = await import("../scripts/pack_cpp.mjs");
  const lock = fs.readFileSync("plugins/Cargo.lock", "utf8");
  assert.ok(lockedSources(lock).some(line => /^z3-src \S+ [0-9a-f]{64}$/.test(line)));
  assert.throws(() => lockedSources(lock, ["no-such-crate"]), /no-such-crate/);
  const key = cacheKey(lock, "c++ 1", "host", "recipe");
  for (const other of [["c++ 2", "host", "recipe"], ["c++ 1", "other", "recipe"], ["c++ 1", "host", "new"]]) assert.notEqual(cacheKey(lock, ...other), key);
  assert.notEqual(cacheKey(lock.replace(/(name = "z3-src"\nversion = ")[^"]+/, "$10.0.0"), "c++ 1", "host", "recipe"), key);
  assert.equal(cacheKey(lock.replace(/(name = "serde"\nversion = ")[^"]+/, "$10.0.0"), "c++ 1", "host", "recipe"), key);
  const manifest = '[workspace]\nmembers = ["a"]\n\n[profile.release]\nlto = "thin"\n';
  assert.deepEqual(buildProfiles(manifest), buildProfiles(manifest.replace('"a"', '"a", "b"')));
  assert.notDeepEqual(buildProfiles(manifest), buildProfiles(manifest.replace("thin", "fat")));
  const facts = linkFacts("cargo:rerun-if-changed=build.rs\nnoise\ncargo:rustc-link-search=native=/old\ncargo:rustc-link-lib=static=z3\ncargo:version_major=4\ncargo:rustc-link-lib=stdc++\n");
  assert.equal(overrideConfig("x86_64-unknown-linux-gnu", facts, "/new"), '[target.x86_64-unknown-linux-gnu.z3]\n'
    + 'rustc-link-lib = ["static=z3","stdc++"]\nrustc-link-search = ["native=/new/z3"]\nversion_major = "4"\n');
  assert.throws(() => linkFacts("cargo:rustc-cfg=x\ncargo:rustc-link-lib=z3"), /rustc-cfg/);
  assert.throws(() => linkFacts(""), /linked nothing/);
});

test("security updates and the weekly audit cover every Rust lockfile, and Dependabot can read the pack workspace", () => {
  const { execFileSync } = require("node:child_process");
  const folders = execFileSync("git", ["ls-files", "*Cargo.lock"], { encoding: "utf8" }).trim().split("\n")
    .map(file => path.posix.dirname(file)).sort();
  const cargo = fs.readFileSync(".github/dependabot.yml", "utf8").split(/^ {2}- /m).find(entry => entry.startsWith('package-ecosystem: "cargo"'));
  assert.deepEqual([...cargo.match(/directories: \[(.+)\]/)[1].matchAll(/"\/([^"]+)"/g)].map(([, name]) => name).sort(), folders);
  const audit = fs.readFileSync(".github/workflows/dependency-audit.yml", "utf8");
  assert.deepEqual(audit.match(/for lock in (.+); do/)[1].split(" ").map(file => path.posix.dirname(file)).sort(), folders);
  const members = [...fs.readFileSync("plugins/Cargo.toml", "utf8").match(/^members = \[([^\]]+)\]/m)[1].matchAll(/"([^"]+)"/g)].map(([, name]) => name);
  assert.ok(members.every(name => !name.includes("*")), "Dependabot cannot read a workspace with wildcards");
  const packs = ["wasm", "native", "labs"].flatMap(kind => fs.readdirSync(path.join("plugins", kind))
    .map(name => `${kind}/${name}/pack`).filter(name => fs.existsSync(path.join("plugins", name, "Cargo.toml"))));
  assert.deepEqual(members.filter(name => /^(wasm|native|labs)\/.+\/pack$/.test(name)).sort(), packs.sort());
});

test("release and publication require successful audits of their verified commit", () => {
  const workflow = name => fs.readFileSync(".github/workflows/" + name + ".yml", "utf8");
  const audit = workflow("dependency-audit");
  assert.match(audit, /workflow_call:/);
  assert.equal(audit.match(/ref: \$\{\{ inputs.sha \|\| github.sha }}/g).length, 4);
  assert.match(audit, /shell: bash\n +run: \|\n +npm audit/);
  const release = workflow("release");
  assert.match(release.split("\n  build:")[0], /cargo xtask bump-version --check/);
  assert.match(release, /dependency-audit.yml\n +with:\n +sha: \$\{\{ needs.verify-ci.outputs.sha }}/);
  assert.match(release, /github-release:\n.+\n +needs: \[.*dependency-audit\]/);
  const publish = workflow("publish");
  assert.match(publish, /dependency-audit.yml\n +with:\n +sha: \$\{\{ needs.prepare.outputs.sha }}/);
  assert.equal(publish.match(/needs: \[prepare, dependency-audit, .+\n +if: always\(\) && needs.dependency-audit.result == 'success'/g).length, 2);
});
