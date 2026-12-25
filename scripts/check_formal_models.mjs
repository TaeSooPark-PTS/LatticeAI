#!/usr/bin/env node
import { spawn } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

const MODELS = {
  ActionLease: {
    constants: { Workers: "{w1, w2, w3}", Budget: 3, MaxInflight: 2, MaxRevocations: 2 },
    rule: "ComparesBeforeWriting",
    invariants: ["NeverMoreThanTheBudget", "EveryReservationIsCounted", "NeverMoreAtOnceThanAllowed", "TheBudgetAddsUp"],
    properties: ["NothingStartsAfterARevocation", "NothingComesBackAfterARevocation", "ARevocationStands"],
  },
  PublicationGate: {
    constants: { Publishers: "{p1, p2, p3}", Revokers: "{r1, r2}", MaxEpoch: 3 },
    rule: "AnnouncesBeforeReading",
    invariants: ["NothingIsPublishedAfterADrainedRevocation", "EveryPublisherIsCounted", "NoPermitOfAClosedScope"],
    properties: ["ARevocationStands"],
  },
  HeldInput: {
    constants: { Hands: "{h1, h2}", Slots: "{s1, s2}", NoSlot: "NoSlot", MaxAborts: 2 },
    rule: "ReadsTheEpochAgain",
    invariants: ["NothingIsDownWithoutARecord", "NothingStaysDownAfterRecovery", "EveryLaterPressWasSeen", "NoSlotHasTwoOwners"],
    properties: [],
  },
  DurableWorkflow: {
    constants: { Runners: "{r1, r2}", Approvers: "{a1, a2}", MaxCrashes: 2, MaxTokens: 2, OneRunnerAtATime: "TRUE" },
    rule: "ComparesRevisions",
    invariants: ["AnApprovalCountsOnce", "NothingRunsWithoutApproval", "AStepRunsAgainOnlyAfterACrash", "AReceiptIsTrue", "ACancelStands"],
    properties: ["NothingRunsAgainOnceItIsRecorded"],
  },
};

const jar = process.argv[2];
if (!jar) {
  console.error("usage: node scripts/check_formal_models.mjs <tla2tools.jar>");
  process.exit(2);
}

const folder = mkdtempSync(path.join(tmpdir(), "lattice-formal-"));

function check(name, holds, overrides = {}) {
  const model = MODELS[name];
  const place = mkdtempSync(path.join(folder, `${name}-`));
  copyFileSync(path.join("rust", "formal", `${name}.tla`), path.join(place, `${name}.tla`));
  const constants = { ...model.constants, [model.rule]: "TRUE", ...overrides };
  const lines = ["SPECIFICATION Spec", "CHECK_DEADLOCK FALSE"];
  for (const [key, value] of Object.entries(constants)) lines.push(`CONSTANT ${key} = ${value}`);
  for (const each of model.invariants) lines.push(`INVARIANT ${each}`);
  for (const each of model.properties) lines.push(`PROPERTY ${each}`);
  writeFileSync(path.join(place, `${name}.cfg`), `${lines.join("\n")}\n`);
  return new Promise((resolve) => {
    const run = spawn("java", ["-XX:+UseParallelGC", "-cp", path.resolve(jar), "tlc2.TLC", "-workers", "2", "-config", `${name}.cfg`, `${name}.tla`], { cwd: place });
    let text = "";
    run.stdout.on("data", (chunk) => (text += chunk));
    run.stderr.on("data", (chunk) => (text += chunk));
    run.on("error", (error) => resolve({ ok: false, line: `${name}: ${error.message}` }));
    run.on("close", () => {
      const states = text.match(/([\d,]+) distinct states found/)?.[1] ?? "no";
      const broken = text.match(/(?:Invariant|Action property|Temporal property) (\w+) is violated/)?.[1];
      const passed = text.includes("Model checking completed. No error has been found.");
      const ok = holds ? passed : Boolean(broken);
      const changed = Object.entries(overrides).map(([key, value]) => `${key} = ${value}`).join(", ");
      const outcome = passed ? "every rule holds" : broken ? `${broken} is violated` : "TLC did not finish";
      resolve({ ok, line: `${name}${changed ? ` with ${changed}` : ""}: ${outcome}, ${states} states`, text: ok ? "" : text });
    });
  });
}

const runs = Object.entries(MODELS).flatMap(([name, model]) => [check(name, true), check(name, false, { [model.rule]: "FALSE" })]);
runs.push(check("DurableWorkflow", false, { OneRunnerAtATime: "FALSE" }));
const results = await Promise.all(runs);
rmSync(folder, { recursive: true, force: true });
for (const { ok, line, text } of results) {
  console.log(`${ok ? "ok    " : "FAILED"} ${line}`);
  if (!ok) console.log(text);
}
process.exit(results.every(({ ok }) => ok) ? 0 : 1);
