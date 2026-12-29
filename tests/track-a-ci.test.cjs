const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const test = require("node:test");

const workflow = name => fs.readFileSync(`.github/workflows/${name}.yml`, "utf8");

test("Linux splits reject missing, unknown and duplicate packages in either command", async () => {
  const { checkCoverage } = await import("../scripts/check_rust_ci.mjs");
  const metadata = { workspace_members: ["a", "b"], packages: ["a", "b"].map(name =>
    ({ name, id: name, targets: [{ doctest: true }] })) };
  const yaml = ["core", "runtime"].map((job, index) => {
    const pkg = metadata.workspace_members[index];
    return `  rust-${job}:
    runs-on: ubuntu-latest
    run: |
      cargo nextest run --no-fail-fast -p ${pkg}
      cargo test --doc -p ${pkg}`;
  }).join("\n");
  checkCoverage(yaml, metadata);
  for (const command of ["--doc", "--no-fail-fast"]) {
    for (const suffix of [" -p a", " -p unknown", ""]) {
      assert.throws(() => checkCoverage(yaml.replace(command + " -p b", command + suffix), metadata));
    }
  }
});

test("the macOS job must test every platform crate", async () => {
  const { checkMacos, MACOS_PLATFORM_CRATES } = await import("../scripts/check_rust_ci.mjs");
  const metadata = { packages: MACOS_PLATFORM_CRATES.map(name => ({ name })) };
  const job = list => `  rust-macos:
    runs-on: macos-latest
    steps:
      - run: cargo nextest run --no-fail-fast${list.map(name => ` -p ${name}`).join("")}`;
  checkMacos(job(MACOS_PLATFORM_CRATES), metadata);
  assert.throws(() => checkMacos(job(MACOS_PLATFORM_CRATES.slice(1)), metadata), /lattice-sandbox/);
  assert.throws(() => checkMacos(job(MACOS_PLATFORM_CRATES).replace("macos-latest", "ubuntu-latest"), metadata));
  assert.throws(() => checkMacos("  other:\n    runs-on: macos-latest", metadata), /rust-macos/);
  checkMacos(workflow("ci"), metadata);
});

test("only verified Dependabot patch and minor updates can queue a merge", () => {
  assert.equal(fs.existsSync(".github/workflows/auto-merge.yml"), false);
  const source = workflow("dependabot-auto-merge");
  assert.doesNotMatch(source, /actions\/checkout|pull_request_target.*checkout/);
  assert.match(source, /\n {2}pull_request:\n/);
  assert.doesNotMatch(source, /pull_request_target/);
  assert.match(source, /github.actor == 'dependabot\[bot\]'/);
  const script = source.split("        run: |\n").at(-1);
  const repo = { full_name: "org/app" };
  const sha = "f".repeat(40);
  for (const [author, kind, names, expected] of [
    ["someone", "patch", "serde", false], ["dependabot[bot]", "major", "serde", false],
    ["dependabot[bot]", "minor", "serde, @tauri-apps/api", false],
    ["dependabot[bot]", "minor", "ort", false], ["dependabot[bot]", "patch", "", false],
    ["dependabot[bot]", "minor", "serde", true], ["dependabot[bot]", "patch", "serde", true],
  ]) {
    const pr = { user: { login: author, type: "Bot" }, base: { repo, ref: "main" }, head: { repo, sha },
      state: "open", draft: false };
    const result = spawnSync("bash", ["-e", "-c", `
      gh() { if [[ "$1" == api ]]; then echo "$FIXTURE"; else echo "$@"; fi; }
      ${script}`], { encoding: "utf8", env: { PATH: process.env.PATH, FIXTURE: JSON.stringify(pr),
      GITHUB_REPOSITORY: repo.full_name, PR_NUMBER: "1", HEAD_SHA: sha, METADATA_OUTCOME: "success",
      UPDATE_TYPE: "version-update:semver-" + kind, DEPENDENCY_NAMES: names } });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.includes("--auto --squash --match-head-commit " + sha), expected, result.stdout);
  }
});

test("sidecar filters cover runtime and worker changes", () => {
  const pattern = new RegExp(workflow("e2e-sidecar").match(/if grep -E '([^']+)'/)[1]);
  for (const path of ["rust/lattice-host/src/supervisor/mod.rs", "rust/lattice-host/src/worker_gateway/allowlist.rs",
    "rust/lattice-egress/src/worker.rs", "rust/fixtures/worker_allowlist.json",
    "latticeai/mlx_prompt_cache.py", "latticeai/mlx_prefix_cache.py", "latticeai/host_watch.py", "latticeai/mlx_thoughts.py",
    "rust/lattice-ingest/src/api.rs", "rust/lattice-ingest-pipeline/src/lib.rs",
    "rust/lattice-retrieval/src/lib.rs", "rust/lattice-search/src/state/wsos.rs",
    "rust/lattice-chat/src/turn.rs", "rust/lattice-chat/src/worker.rs",
    "rust/lattice-auth/src/csrf.rs", "rust/lattice-platform/src/lib.rs"]) assert.match(path, pattern);
  assert.doesNotMatch("rust/lattice-sandbox/src/lib.rs", pattern);
  assert.doesNotMatch("docs/README.md", pattern);
});

test("daily CI runs only visual and the release gate matches the full matrix", async () => {
  const { requiredJobs } = await import("../scripts/verify_release_ci.mjs");
  const ci = workflow("ci");
  assert.match(ci, /schedule:\n    - cron: "17 3 \* \* \*"/);
  assert.match(ci, /pull_request:\n    branches: \[main\]/);
  assert.match(ci, /workflow_dispatch: \{\}/);
  const jobs = ci.split("\njobs:\n")[1].split(/^  (?=[\w-]+:\s*$)/m);
  const names = [];
  for (const job of jobs.filter(Boolean)) {
    const id = job.trimStart().split(":")[0];
    assert.notEqual(id, "integration");
    const always = "github.event_name != 'schedule'";
    const only = { "rust-windows": "windows", "rust-macos": "macos", "formal-proofs": "proofs" }[id];
    const expected = id === "visual" ? undefined
      : only ? `\${{ !cancelled() && ${always} && needs.scope.outputs.${only} != 'false' }}`
        : /^    needs: pack-cpp$/m.test(job) ? `\${{ !cancelled() && ${always} }}` : always;
    assert.equal(job.match(/^    if: (.+)$/m)?.[1], expected, id);
    if (only) assert.match(job, /^    needs: scope$/m);
    if (id === "rust-runtime") assert.match(job, /cargo nextest run .* -p lattice-host\b/);
    if (id === "test") {
      for (const [, os, version] of job.matchAll(/- os: (\S+)\s+python-version: "([^"]+)"/g)) {
        names.push(`Test (Python ${version} on ${os})`);
      }
    } else if (id !== "checkout-proof") names.push(job.match(/^    name: (.+)$/m)[1]);
  }
  assert.deepEqual(names.sort(), [...requiredJobs].sort());
});

test("the joined jobs still check every desktop, proof and Windows step", async () => {
  const { PROVEN_CRATES } = await import("../scripts/ci_scope.mjs");
  const jobs = Object.fromEntries(workflow("ci").split("\njobs:\n")[1].split(/^  (?=[\w-]+:\s*$)/m).filter(Boolean)
    .map(job => [job.split(":")[0], job]));
  const steps = id => jobs[id].split(/^      - /m).slice(1);
  for (const desktop of ["x11", "sway", "gnome"]) {
    const step = steps("linux-desktop").filter(text => text.includes(`scripts/linux_desktops.sh ${desktop}\n`));
    assert.equal(step.length, 1, desktop);
    assert.match(step[0], /if: \$\{\{ !cancelled\(\) && steps\.desktop-tests\.outcome == 'success' \}\}/);
  }
  for (const crate of PROVEN_CRATES) {
    const step = steps("formal-proofs").filter(text => text.includes(`working-directory: rust/${crate}\n`));
    assert.equal(step.length, 1, crate);
    assert.match(step[0], /run: cargo kani -Z stubbing/);
    assert.ok(step[0].includes(`needs.scope.outputs.${crate} != 'false'`) && jobs.scope.includes(`${crate}: \${{ steps.scope.outputs.${crate} }}`));
  }
  const windows = steps("rust-windows");
  const first = windows.findIndex(text => text.includes("cargo nextest run --workspace --no-fail-fast"));
  assert.ok(first > 0);
  for (const needed of ["cargo test --doc --workspace", "--test live --no-run", "--skip target_window", "a_window_of_an_administrator_is_never_driven",
    "-p lattice-desktop-windows --lib -- --ignored", "--bin lattice-egressd", "--check-network", "network-rule.wxs"]) {
    const place = windows.findIndex(text => text.includes(needed));
    assert.ok(place > first, needed);
    assert.match(windows[place], /if: \$\{\{ !cancelled\(\) \}\}/, needed);
  }
  assert.match(jobs["rust-runtime"], /node --test tests\/ltcai-search\.test\.cjs/);
  assert.match(jobs.frontend, /node --test tests\/ltcai-launcher\.test\.cjs/);
  assert.match(jobs.frontend, /node --test [^\n]*tests\/pypi-release\.test\.mjs/);
  assert.equal(require("../package.json").scripts["test:cli"], "node --test tests/ltcai-launcher.test.cjs tests/ltcai-search.test.cjs");
});

test("Chromium setup skips installed libraries and reserves desktop dependencies for sidecar", async () => {
  const { missingLibraries, checkWorkflows } = await import("../scripts/check_ubuntu_runner_compat.mjs");
  const action = fs.readFileSync(".github/actions/setup-chromium/action.yml", "utf8");
  assert.match(action, /default: "false"/);
  assert.match(action, /--chromium-only/);
  assert.match(workflow("e2e-sidecar"), /sidecar: "true"/);
  const cache = missingLibraries("", true).map(group => group.soname).join("\n");
  assert.deepEqual(missingLibraries(cache, true), []);
  assert.deepEqual(missingLibraries(cache, false).map(group => group.requiredBy), ["tauri", "tauri"]);
  assert.deepEqual(checkWorkflows().errors, []);
});

test("every job that builds packs has the C++ tools that Z3 needs", () => {
  const jobs = ["ci", "release"].flatMap(name => workflow(name).split(/^(?=  [a-z][a-z0-9-]*:$)/m)
    .filter(job => /working-directory: plugins|build_native\.mjs host|desktop:tauri:build/.test(job) && !/runs-on: windows/.test(job)));
  assert.equal(jobs.length, 4);
  for (const job of jobs) {
    const tools = job.indexOf("uses: ./.github/actions/setup-cpp");
    const build = job.search(/run: (?:cargo (?:clippy|test|pack)|node scripts\/build_native|npm run desktop:tauri:build)/);
    assert.ok(tools > 0 && tools < build, job.split("\n")[0]);
  }
  const action = fs.readFileSync(".github/actions/setup-cpp/action.yml", "utf8");
  assert.match(action, /cmake g\+\+ make python3/);
});
