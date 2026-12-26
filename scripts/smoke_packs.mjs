#!/usr/bin/env node
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assets from "./host_assets.cjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const asset = assets.target(`${process.platform}-${process.arch}`);
const only = new Set(process.argv.slice(2));
const needsApplication = ["documents", "nodes", "edges", "http", "records"];
const fromTheRun = new Set(["mapped", "taken_ms"]);
const aboutToday = new Set(["calendar-caldav/brief.json"]);
const inTheApplication = new Map([["cloud-live/no-network.json", "denied"]]);
const workbook = path.join(root, "rust", "fixtures", "native_parity", "parse", "sparse.xlsx");
const pause = ms => new Promise(done => setTimeout(done, ms));

const place = mkdtempSync(path.join(os.tmpdir(), "lattice-packs-"));
const installed = path.join(place, "bin");
mkdirSync(installed);
cpSync(path.join(root, asset.assetName), path.join(installed, asset.binaryName));
for (const helper of asset.helpers) {
  const file = path.join(root, helper.assetName);
  if (helper.packs) assets.openShelf(readFileSync(file), path.join(installed, "packs"));
  else cpSync(file, path.join(installed, helper.binaryName));
}

const freePort = () => new Promise((done, failed) => {
  const server = createServer().on("error", failed).listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});

const port = await freePort();
const home = path.join(place, "home");
const agentFolder = path.join(place, "agent");
mkdirSync(home);
mkdirSync(agentFolder);
const { LD_LIBRARY_PATH } = process.env;
const libraries = LD_LIBRARY_PATH ? { LD_LIBRARY_PATH } : {};
const host = spawn(path.join(installed, asset.binaryName), ["serve", "--port", String(port)], {
  cwd: place, stdio: ["ignore", "ignore", "pipe"],
  env: { ...libraries, PATH: process.env.PATH, HOME: home, TMPDIR: os.tmpdir(), LATTICEAI_DATA_DIR: path.join(place, "data"), LATTICEAI_WORKER: "off", LATTICEAI_AGENT_ROOT: agentFolder },
});
let log = "";
host.stderr.on("data", part => { log = (log + part).slice(-20000); });

let token = "";
async function call(method, route, body, raw) {
  const headers = { authorization: `Bearer ${token}` };
  if (body !== undefined) headers["content-type"] = raw ? "application/octet-stream" : "application/json";
  const answer = await fetch(`http://127.0.0.1:${port}${route}`, { method, headers, body: raw ? body : body && JSON.stringify(body) });
  const text = await answer.text();
  if (!answer.ok) throw Object.assign(Error(`${method} ${route}: ${answer.status} ${text}`), { answer: text.startsWith("{") ? JSON.parse(text) : {} });
  return text ? JSON.parse(text) : null;
}

const close = (left, right) => typeof left === "number" && typeof right === "number" ? Math.abs(left - right) <= 1e-9 * Math.max(1, Math.abs(left)) : left === right;
function differs(expected, actual, at = "") {
  if (Array.isArray(expected)) {
    if (!Array.isArray(actual) || actual.length !== expected.length) return at || "/";
    return expected.map((value, index) => differs(value, actual[index], `${at}/${index}`)).find(Boolean);
  }
  if (expected && typeof expected === "object") {
    if (!actual || typeof actual !== "object") return at || "/";
    return Object.entries(expected).filter(([key]) => !fromTheRun.has(key)).map(([key, value]) => differs(value, actual[key], `${at}/${key}`)).find(Boolean);
  }
  return close(expected, actual) ? undefined : `${at || "/"} is ${JSON.stringify(actual)}`;
}

async function runCase(id, name, test, folder) {
  let result;
  if (`${test.input?.document}`.endsWith(".xlsx")) cpSync(workbook, path.join(agentFolder, test.input.document));
  try {
    const files = [];
    for (const { slot, path: name, media_type } of test.files ?? []) {
      const query = new URLSearchParams({ name, media_type });
      const sent = await call("POST", `/api/packs/files?${query}`, readFileSync(path.join(folder, name)), true);
      files.push({ slot, file: sent.file });
    }
    const { run } = await call("POST", `/api/packs/installed/${id}/runs`, { action: test.action, input: test.input, files, locale: "ko", utc_offset_minutes: 540 });
    for (;;) {
      result = await call("GET", `/api/packs/runs/${run}`);
      for (const question of result.questions) await call("POST", `/api/packs/questions/${question.id}`, { approve: true });
      if (result.run.status !== "running") break;
      await pause(10);
    }
  } catch (error) {
    if (!error.answer) throw error;
    result = { run: { status: "failed", error: { code: error.answer.code, message: error.answer.detail } } };
  }
  const { status, error, result: finished } = result.run;
  const refused = inTheApplication.get(`${id}/${name}`) ?? test.expect.error;
  if (refused) return error?.code === refused ? undefined : `expected ${refused}, got ${error?.code ?? status}`;
  if (status !== "done") return `${error?.code}: ${error?.message}`;
  if (aboutToday.has(`${id}/${name}`)) return undefined;
  const { output, files: golden } = test.expect.files ?? { output: test.expect.output };
  const wrong = differs(output, finished.output);
  if (wrong || !golden) return wrong;
  const names = finished.files.map(file => file.name);
  if (names.toSorted().join() !== Object.keys(golden).toSorted().join()) return `wrote ${names.join()}`;
  return finished.files.find(file => file.sha256 !== assets.digest(readFileSync(path.join(folder, golden[file.name]))))?.name;
}

async function check(pack) {
  const { id, kind, labs, capabilities } = pack.manifest;
  const folder = path.join(root, "plugins", labs ? "labs" : kind, id, "pack", "cases");
  const cases = readdirSync(folder).filter(name => name.endsWith(".json")).map(name => [name, JSON.parse(readFileSync(path.join(folder, name)))])
    .filter(([, test]) => test.action && !needsApplication.some(key => test[key]));
  const enable = async () => {
    await call("POST", "/api/packs/install", { pack: id });
    await call("POST", `/api/packs/installed/${id}/enable`, { rights: pack.rights });
  };
  const problems = [];
  await enable();
  for (const [index, [name, test]] of cases.entries()) {
    if (index > 0 && capabilities.store) {
      await call("DELETE", `/api/packs/installed/${id}?records=true`);
      await enable();
    }
    const problem = await runCase(id, name, test, folder);
    if (problem) problems.push(`${name}: ${problem}`);
  }
  return { id, cases: cases.length, problems };
}

let failed = 0;
try {
  const known = path.join(home, ".ltcai", "host.json");
  for (let tries = 0; !existsSync(known) && tries < 300; tries += 1) await pause(100);
  token = JSON.parse(readFileSync(known, "utf8")).token;
  const { packs } = await call("GET", "/api/packs");
  const wanted = packs.filter(pack => !only.size || only.has(pack.manifest.id));
  if (!wanted.length) throw Error("No packs came with the program");
  const waiting = [...wanted];
  await Promise.all(Array.from({ length: 4 }, async () => {
    for (let pack = waiting.shift(); pack; pack = waiting.shift()) {
      const { id, cases, problems } = await check(pack);
      failed += problems.length;
      console.log(`${problems.length ? "FAILED" : "ok    "} ${id} (${cases} cases)`);
      for (const problem of problems) console.log(`       ${problem.slice(0, 400)}`);
    }
  }));
} catch (error) {
  failed += 1;
  console.error(error, log.slice(-3000));
} finally {
  host.kill("SIGTERM");
  await Promise.race([new Promise(done => host.once("exit", done)), pause(10000)]);
  host.kill("SIGKILL");
  rmSync(place, { recursive: true, force: true });
}
process.exitCode = failed ? 1 : 0;
