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

test("only verified Dependabot patch and minor updates can queue a merge", () => {
  assert.equal(fs.existsSync(".github/workflows/auto-merge.yml"), false);
  const source = workflow("dependabot-auto-merge");
  assert.doesNotMatch(source, /actions\/checkout|pull_request_target.*checkout/);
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
  for (const path of ["rust/lattice-supervisor/src/lib.rs", "rust/lattice-gateway-core/src/allowlist.rs",
    "rust/lattice-inference/src/worker.rs", "rust/fixtures/worker_allowlist.json",
    "latticeai/mlx_prompt_cache.py", "latticeai/mlx_prefix_cache.py"]) assert.match(path, pattern);
  assert.doesNotMatch("docs/README.md", pattern);
});
