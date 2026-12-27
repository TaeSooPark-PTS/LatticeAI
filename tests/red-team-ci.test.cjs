const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");

const workflow = readFileSync(".github/workflows/ci.yml", "utf8");
const corpus = JSON.parse(readFileSync("rust/fixtures/redteam/corpus.json", "utf8"));
const step = "      - name: Red-team regression corpus\n";

test("the red-team corpus blocks CI", async () => {
  const { checkRedTeam } = await import("../scripts/check_rust_ci.mjs");
  checkRedTeam(workflow, corpus);
  assert.throws(() => checkRedTeam(workflow.replace("'binary(red_team)'", "'binary(other)'"), corpus), /in one step/);
  assert.throws(() => checkRedTeam(workflow.replace(/(--no-tests=fail.*) -p lattice-host /, "$1 "), corpus), /must test lattice-host/);
  assert.throws(() => checkRedTeam(workflow.replace(step, `${step}        continue-on-error: true\n`), corpus), /neither skipped/);
  assert.throws(() => checkRedTeam(workflow.replace(step, `${step}        if: false\n`), corpus), /neither skipped/);
  const fewer = { ...corpus, cases: corpus.cases.filter(entry => entry.category !== "sql_escape") };
  assert.throws(() => checkRedTeam(workflow, fewer), /no sql_escape/);
});
