const assert = require("node:assert/strict");
const fs = require("node:fs");
const test = require("node:test");

const baseline = JSON.parse(fs.readFileSync("datasets/rag_eval_baseline.json", "utf8"));

function reportAt(scale, leaks = 0) {
  const reports = {};
  for (const pipeline of ["neural", "reranked"]) {
    for (const [set, floors] of Object.entries(baseline.floors[pipeline])) {
      reports[set] ??= {};
      for (const mode of ["Constant", "ValidFrom"]) {
        reports[set][mode] ??= {};
        reports[set][mode][pipeline] = {
          workspace_boundary_leaks: leaks,
          ...Object.fromEntries(Object.entries(floors).map(([metric, floor]) => [metric, Math.min(1, floor * scale)])),
        };
      }
    }
  }
  return reports;
}

test("the committed baseline covers every set for both neural pipelines", () => {
  for (const pipeline of ["hash", "neural", "reranked"]) {
    assert.deepEqual(Object.keys(baseline.floors[pipeline]).sort(), ["rag_eval_ko_v1", "rag_eval_longdoc_v1", "rag_eval_v1"]);
  }
});

test("a report at or above every floor passes and a drop fails", async () => {
  const { compare, markdown } = await import("../scripts/check_rag_regression.mjs");
  assert.deepEqual(compare(baseline, reportAt(1)).failures, []);
  const dropped = compare(baseline, reportAt(0.9));
  assert.ok(dropped.failures.length > 0);
  assert.match(markdown(dropped), /REGRESSED/);
  assert.match(compare(baseline, reportAt(1, 1)).failures.join("\n"), /workspace leak/);
  const missing = reportAt(1);
  delete missing.rag_eval_ko_v1;
  assert.match(compare(baseline, missing).failures.join("\n"), /rag_eval_ko_v1: no report/);
});
