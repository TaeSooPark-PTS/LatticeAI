#!/usr/bin/env node
import assert from "node:assert/strict";
import { X509Certificate } from "node:crypto";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import tls from "node:tls";
import { fileURLToPath } from "node:url";
import { startApp } from "./lib/packed_app.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const labs = path.join(root, "plugins", "labs");
const models = process.env.LATTICE_MODELS;
const place = mkdtempSync(path.join(os.tmpdir(), "lattice-labs-"));
const trusted = path.join(place, "trusted.pem");
const media = { ".json": "application/json", ".jsonl": "application/jsonl", ".y4m": "video/x-yuv4mpeg", ".png": "image/png", ".wav": "audio/wav", ".csv": "text/csv" };

const give = (app, slot, file) => app.give(slot, path.basename(file), readFileSync(file), media[path.extname(file)] ?? "application/octet-stream");

async function model(app, name, slot = "model") {
  const folder = path.join(models, name);
  return Promise.all(readdirSync(folder).map(file => give(app, slot, path.join(folder, file))));
}

async function made(app, result, name) {
  const index = result.files.findIndex(file => file.name === name);
  assert.notEqual(index, -1, `${name} is missing`);
  return app.file(result.run, index);
}

async function dataset(app) {
  const pack = "training-dataset";
  await app.install(pack);
  const sentences = Array.from({ length: 40 }, (_, at) => `Row ${at} of the orchard was planted in ${1900 + at} and gives ${at * 7 + 3} baskets.`);
  await app.upload("orchard.md", `# Orchard\n\n${sentences.join("\n\n")}\n`);
  const { nodes } = await app.call("GET", "/knowledge-graph/graph");
  const { id } = nodes.find(node => `${node.title ?? node.label}`.includes("orchard"));
  await app.run(pack, "approve", { id, rights: { basis: "own_work", holder: "The orchard" } });
  const taken = await app.run(pack, "snapshot", { name: "orchard" });
  assert.equal(taken.output.sources, 1);
  const [samples, record] = [await made(app, taken, "samples.jsonl"), await made(app, taken, "record.json")];
  const files = async text => [await app.give("samples", "samples.jsonl", text, "application/jsonl"), await app.give("record", "record.json", record, "application/json")];
  assert.equal((await app.run(pack, "check", {}, await files(samples))).output.samples, taken.output.samples);
  await assert.rejects(async () => app.run(pack, "check", {}, await files(Buffer.concat([samples, samples]))));
  return `${taken.output.samples} samples with ${taken.output.markers} hidden markers, and a changed copy is refused`;
}

async function federated(app, other) {
  const pack = "federated-query";
  const table = "who,team,days\na,red,3\nb,blue,4\nc,red,5\n";
  for (const side of [app, other]) await side.install(pack);
  const [own, theirs] = await Promise.all([app, other].map(async side => (await side.run(pack, "identity")).output.key));
  await app.run(pack, "pair", { name: "Other side", key: theirs, limit: 250 });
  await other.run(pack, "pair", { name: "This side", key: own, limit: 250 });
  await other.run(pack, "publish", { table: "staff", limit: 500, totals: [{ id: "people", title: "People", person: "who", measure: { kind: "count" } }] }, [await other.give("table", "staff.csv", table, "text/csv")]);
  const pass = async (from, result, to, slot) => [await to.give(slot, `${slot}.json`, await from.file(result.run, 0), "application/json")];
  const asked = await app.run(pack, "ask", { to: theirs, total: "staff/people", cost: 200 });
  const review = await other.run(pack, "review", {}, await pass(app, asked, other, "question"));
  assert.equal(review.output.problem, null);
  const answered = await other.run(pack, "answer", {}, await pass(app, asked, other, "question"));
  const read = await app.run(pack, "read", {}, await pass(other, answered, app, "answer"));
  assert.equal(read.output.figures.length, 1);
  return `two applications, one blurred total for ${read.output.cost} of 250`;
}

async function interlock(app) {
  const pack = "homelab-interlock";
  await app.install(pack);
  const { action, input } = JSON.parse(readFileSync(path.join(labs, pack, "pack", "cases", "off-without-a-test.json")));
  await app.run(pack, action, input);
  await assert.rejects(app.run(pack, "prepare", { name: input.name, command: input.commands[0].name }));
  return "a machine whose stop was never tested stays locked";
}

async function lora(app) {
  const pack = "local-lora";
  await app.install(pack);
  const lesson = async (slot, name) => give(app, slot, path.join(models, "lessons", name));
  const base = await model(app, "toy");
  const [samples, record] = [await lesson("samples", "samples.jsonl"), await lesson("record", "record.json")];
  const taught = await app.run(pack, "teach", { name: "tags", steps: 600, rate: 0.005, rank: 16, batch: 32, when: "plugged" }, [...base, samples, record]);
  const adapter = [await app.give("adapter", "adapter.safetensors", await app.file(taught.run, 0), "application/octet-stream")];
  await assert.rejects(app.run(pack, "ask", { prompt: "tag river>" }, [...base, ...adapter]));
  const judged = (await app.run(pack, "judge", {}, [...base, ...adapter, samples, record, await lesson("questions", "own.jsonl"), await lesson("general", "general.jsonl")])).output.adapter;
  const { answer } = (await app.run(pack, "ask", { prompt: "tag river>", most: 8 }, [...base, ...adapter])).output;
  return `taught in ${taught.output.seconds} s, trial ${JSON.stringify(judged.trial)}, answers ${JSON.stringify(answer)}`;
}

async function speculative(app) {
  const pack = "speculative-next";
  await app.install(pack);
  const files = [...await model(app, "target"), ...await model(app, "draft", "draft")];
  const questions = [{ prompt: "The people of the " }, { prompt: "It is the duty of " }].map(line => JSON.stringify(line)).join("\n");
  const tried = (await app.run(pack, "try", { most: 64 }, [...files, await app.give("questions", "questions.jsonl", questions, "application/jsonl")])).output;
  assert.equal(tried.same, true);
  const { way } = (await app.run(pack, "ask", { prompt: "The people of the ", most: 32 }, files)).output;
  return `three ways with the same words, then answered by ${way}`;
}

async function sharding(app, other) {
  const pack = "layer-sharding";
  for (const side of [app, other]) await side.install(pack);
  const { on } = await app.call("POST", "/api/packs/nearby/on", { pack, minutes: 5 });
  const { hostname } = new URL(on.numeric);
  for (const side of [app, other]) await side.call("POST", `/api/packs/installed/${pack}/hosts`, { hosts: [hostname] });
  const authority = new X509Certificate(readFileSync(path.join(app.data, readdirSync(app.data, { recursive: true }).find(file => file.endsWith("authority.crt")))));
  writeFileSync(trusted, [...tls.rootCertificates, authority.toString()].join("\n"));
  const { nearby } = (await app.run(pack, "open")).output;
  const link = await app.call("POST", "/api/packs/nearby/links", nearby);
  const url = link.url.replace(on.origin, on.numeric);
  const helping = other.run(pack, "help", { address: url, minutes: 2 }, await model(other, "target"));
  const asking = app.run(pack, "ask", { address: url, prompts: Array.from({ length: 8 }, (_, at) => `Article ${at} says that `), most: 32, compare: true }, await model(app, "target"));
  helping.catch(() => undefined);
  const { output } = await Promise.race([asking, helping.then(() => asking)]);
  assert.equal(output.computers, 2, JSON.stringify(output));
  assert.equal(output.same, true);
  assert.equal(output.answers.length, 8);
  return `${output.computers} applications on one computer, ${output.own_layers} and ${output.other_layers} layers, ${output.gain} times alone, the same words`;
}

async function hetero(app) {
  const pack = "hetero-scheduler";
  await app.install(pack);
  const files = await model(app, "target");
  const seen = (await app.run(pack, "look", { played: true }, files)).output;
  const { output } = await app.run(pack, "ask", { prompt: "The people of the ", most: 32, compare: true, played: true }, files);
  assert.equal(output.same, true);
  return `${seen.processors.length} processors, ${output.speed_gain} times the best alone, the same words`;
}

async function stem(app) {
  const pack = "audio-stem";
  await app.install(pack);
  const folder = path.join(labs, pack, "pack");
  const song = path.join(folder, "cases", "silence.wav");
  const weights = ["vocals", "drums"].map(name => give(app, "model", path.join(folder, "tests", "files", `${name}.safetensors`)));
  const parted = await app.run(pack, "separate", { format: "float32" }, [await give(app, "song", song), ...await Promise.all(weights)]);
  assert.deepEqual(parted.output.parts.map(({ part }) => part), ["vocals", "drums", "rest"]);
  assert.equal(parted.files.length, 3);
  return `${parted.output.parts.length} parts`;
}

async function matte(app) {
  const pack = "video-matte";
  await app.install(pack);
  const folder = path.join(labs, pack, "pack", "cases");
  const film = await give(app, "video", path.join(folder, "block.y4m"));
  const picked = await app.run(pack, "pick", { x: 6, y: 4, width: 14, height: 16, edge: "sharp" }, [film]);
  const mask = await app.give("mask", "mask-000000.png", await made(app, picked, "mask-000000.png"), "image/png");
  const cut = await app.run(pack, "cut", { edge: "sharp" }, [film, mask]);
  const found = await app.give("found", "matte.y4m", await made(app, cut, "matte.y4m"), "video/x-yuv4mpeg");
  const { output } = await app.run(pack, "measure", {}, [found, await give(app, "truth", path.join(folder, "block-truth.y4m"))]);
  assert.ok(output.overlap > 0.9, `overlap ${output.overlap}`);
  return `picked, cut and measured, overlap ${output.overlap}`;
}

const all = {
  "training-dataset": dataset, "federated-query": federated, "homelab-interlock": interlock, "local-lora": models && lora, "speculative-next": models && speculative,
  "layer-sharding": models && sharding, "hetero-scheduler": models && hetero, "audio-stem": stem, "video-matte": matte,
};
const only = process.argv.slice(2);
writeFileSync(trusted, tls.rootCertificates.join("\n"));
const [app, other] = [await startApp(root, { SSL_CERT_FILE: trusted }), await startApp(root, { SSL_CERT_FILE: trusted })];
try {
  for (const [id, scenario] of Object.entries(all)) {
    if (only.length && !only.includes(id)) continue;
    if (!scenario) console.log(`left   ${id}: LATTICE_MODELS names no folder of models`);
    else await scenario(app, other).then(text => console.log(`ok     ${id}: ${text}`), error => {
      console.log(`FAILED ${id}: ${error.message.slice(0, 1000)}`);
      process.exitCode = 1;
    });
  }
  if (process.exitCode) console.error(app.log().slice(-2000), other.log().slice(-2000));
} finally {
  await Promise.all([app.stop(), other.stop()]);
  rmSync(place, { recursive: true, force: true });
}
