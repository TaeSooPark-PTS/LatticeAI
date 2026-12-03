const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const { workerPlan, needsWorker } = require(path.join(__dirname, "..", "bin", "ltcai.js"));

test("non Apple Silicon hosts never prepare a Python worker", () => {
  for (const [platform, arch] of [["linux", "x64"], ["win32", "x64"], ["darwin", "x64"], ["linux", "arm64"]]) {
    assert.equal(workerPlan({}, platform, arch), "native-only");
    assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "1" }, platform, arch), "native-only");
  }
});

test("Apple Silicon installs the MLX worker only when MLX is explicitly enabled", () => {
  assert.equal(workerPlan({}, "darwin", "arm64"), "reuse");
  assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "1" }, "darwin", "arm64"), "install");
  assert.equal(workerPlan({ LTCAI_ENABLE_MLX: "true" }, "darwin", "arm64"), "install");
  assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "0" }, "darwin", "arm64"), "reuse");
});

test("a pinned interpreter is respected on every platform", () => {
  assert.equal(workerPlan({ LATTICEAI_WORKER_PYTHON: "/opt/py" }, "linux", "x64"), "pinned");
});

test("worker preparation is skipped for subcommands and explicit opt-outs", () => {
  assert.equal(needsWorker(["search", "x"], {}), false);
  assert.equal(needsWorker(["serve", "--worker-mode", "disabled"], {}), false);
  assert.equal(needsWorker(["serve"], { LATTICEAI_WORKER_MODE: "disabled" }), false);
  assert.equal(needsWorker(["serve"], {}), true);
});
