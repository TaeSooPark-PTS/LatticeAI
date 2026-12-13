#!/usr/bin/env node
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export const METRICS = ["recall_at_5", "mrr", "ndcg_at_10"];
export const PIPELINES = ["neural", "reranked"];
export const MODES = ["Constant", "ValidFrom"];

export function compare(baseline, reports) {
  const rows = [];
  const failures = [];
  for (const pipeline of PIPELINES) {
    for (const [set, floors] of Object.entries(baseline.floors?.[pipeline] ?? {})) {
      const report = reports[set];
      if (!report) {
        failures.push(`${set}: no report was produced`);
        continue;
      }
      for (const mode of MODES) {
        const measured = report[mode]?.[pipeline];
        if (!measured) {
          failures.push(`${set}/${mode}/${pipeline}: missing from the report`);
          continue;
        }
        if (measured.workspace_boundary_leaks !== 0) {
          failures.push(`${set}/${mode}/${pipeline}: ${measured.workspace_boundary_leaks} workspace leak(s)`);
        }
        for (const metric of METRICS) {
          const floor = floors[metric];
          const value = measured[metric];
          const ok = typeof value === "number" && Number.isFinite(value) && value + 1e-9 >= floor;
          rows.push({ set, mode, pipeline, metric, value, floor, ok });
          if (!ok) failures.push(`${set}/${mode}/${pipeline}.${metric} regressed: ${value} < ${floor}`);
        }
      }
    }
  }
  return { rows, failures };
}

export function markdown({ rows, failures }) {
  const lines = ["## Neural RAG regression gate", "", "| Set | Mode | Pipeline | Metric | Value | Floor | |", "|---|---|---|---|---|---|---|"];
  for (const row of rows) {
    const value = typeof row.value === "number" ? row.value.toFixed(4) : "-";
    lines.push(`| ${row.set} | ${row.mode} | ${row.pipeline} | ${row.metric} | ${value} | ${row.floor.toFixed(2)} | ${row.ok ? "ok" : "REGRESSED"} |`);
  }
  if (failures.length) lines.push("", "### Regressions", "", ...failures.map(line => `- ${line}`));
  return lines.join("\n") + "\n";
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const dir = process.argv[2];
  if (!dir) {
    console.error("usage: node scripts/check_rag_regression.mjs <neural-eval-dir> [baseline.json]");
    process.exit(2);
  }
  const baseline = JSON.parse(readFileSync(process.argv[3] ?? "datasets/rag_eval_baseline.json", "utf8"));
  const sets = new Set(PIPELINES.flatMap(pipeline => Object.keys(baseline.floors?.[pipeline] ?? {})));
  const reports = {};
  for (const set of sets) {
    const file = join(dir, set, "report.json");
    if (existsSync(file)) reports[set] = JSON.parse(readFileSync(file, "utf8"));
  }
  const result = compare(baseline, reports);
  const summary = markdown(result);
  process.stdout.write(summary);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  if (result.failures.length) process.exit(1);
}
