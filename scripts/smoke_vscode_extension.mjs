#!/usr/bin/env node
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "playwright";

const [app, tokenFile] = process.argv.slice(2);
if (!tokenFile) {
  console.error("usage: node scripts/smoke_vscode_extension.mjs <address of a running app> <its install_token file>");
  process.exit(2);
}
const token = readFileSync(tokenFile, "utf8").trim();
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const code = process.env.LATTICE_VSCODE ?? "/Applications/Visual Studio Code.app/Contents/MacOS/Code";
const PACK = "ide-browser-connector";
const SECRET = "only-in-the-file-4711";

const home = realpathSync(mkdtempSync(path.join(os.tmpdir(), "lattice-vscode-")));
const place = (...parts) => path.join(home, ...parts);
mkdirSync(place("work", ".vscode"), { recursive: true });
writeFileSync(place("work", "app.py"), `print("${SECRET}")\n`);
writeFileSync(place("work", ".vscode", "tasks.json"), "{}\n");
writeFileSync(place("outside.txt"), "outside\n");
cpSync(path.join(root, "vscode-extension"), place("extension"), { recursive: true, filter: (file) => !file.includes("node_modules") });
cpSync(path.join(root, "scripts", "vscode_smoke_steps.cjs"), place("steps.cjs"));

async function call(method, route, body) {
  const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
  const answer = await fetch(app + route, { method, headers, body: body && JSON.stringify(body) });
  const text = await answer.text();
  assert.ok(answer.ok, `${method} ${route}: ${answer.status} ${text}`);
  return text ? JSON.parse(text) : null;
}
const live = async () => (await call("GET", "/api/documents/reports")).reporting;

const reports = [];
const uri = (...parts) => pathToFileURL(place(...parts)).href;
async function report(look) {
  for (let left = 150; left > 0; left -= 1) {
    const found = reports.findLast(look);
    if (found) return found;
    await new Promise((done) => setTimeout(done, 100));
  }
  throw Error(`no such report: ${JSON.stringify(reports.slice(-3))}`);
}
const of = (file, more = () => true) => report((each) => each.sent.document?.file === file && more(each));

let first;
let done = 0;
const steps = {
  "nothing before the switch": async () => {
    assert.equal(reports.length, 0);
    assert.deepEqual(await live(), []);
  },
  "the open file": async () => {
    first = await of(uri("work", "app.py"));
    assert.deepEqual([first.got.checked, first.got.usable, first.got.signs, first.got.places], [true, true, [], []]);
    assert.equal(first.sent.document.unsaved, false);
    assert.deepEqual(await live(), ["vscode"]);
  },
  "the change": async () => {
    const changed = await of(uri("work", "app.py"), ({ sent }) => sent.document.unsaved);
    assert.ok(changed.sent.document.revision > first.sent.document.revision && changed.got.usable);
    const old = await call("POST", "/api/documents/reports", { client: "vscode", document: { ...first.sent.document, sha256: "0".repeat(64) } });
    assert.equal(old.usable, false, "an older state with other content is refused");
  },
  "a file that runs programs": async () => {
    assert.ok((await of(uri("work", ".vscode", "tasks.json"))).got.usable);
  },
  "a file outside the folder": async () => {
    assert.deepEqual((await of(uri("outside.txt"))).got.signs, ["outside_workspace"]);
  },
  "a terminal": async () => {
    assert.deepEqual((await report(({ sent }) => sent.document?.places.includes("terminal"))).got.places, ["terminal"]);
  },
  "the end": async () => {
    await report(({ sent }) => sent.on === false);
    assert.deepEqual(await live(), []);
    assert.doesNotMatch(JSON.stringify(reports), new RegExp(SECRET));
  },
};

// WHY: the extension reports only from the window in front, and a test must also run while others work.
async function front() {
  const known = place("user", "DevToolsActivePort");
  for (let left = 200; left > 0 && !existsSync(known); left -= 1) await new Promise((done) => setTimeout(done, 100));
  const debug = await chromium.connectOverCDP(`http://127.0.0.1:${readFileSync(known, "utf8").split("\n")[0]}`);
  const [context] = debug.contexts();
  const window = context.pages()[0] ?? await context.waitForEvent("page");
  const session = await context.newCDPSession(window);
  await session.send("Emulation.setFocusEmulationEnabled", { enabled: true });
}

const between = createServer((request, response) => {
  let body = "";
  request.on("data", (part) => { body += part; });
  request.on("end", async () => {
    try {
      const step = decodeURIComponent(request.url).match(/^\/step\/(.+)$/)?.[1];
      if (step) {
        await steps[step]();
        done += 1;
        console.log(`ok ${step}`);
        response.end("ok");
        return;
      }
      const answer = await fetch(app + request.url, {
        method: request.method, body: body || undefined,
        headers: { authorization: request.headers.authorization ?? "", "content-type": "application/json" },
      });
      const text = await answer.text();
      if (request.url === "/api/documents/reports") reports.push({ sent: JSON.parse(body), got: JSON.parse(text) });
      response.writeHead(answer.status, { "content-type": "application/json" }).end(text);
    } catch (error) {
      console.error(error.message);
      response.writeHead(500).end(error.message);
    }
  });
});
await new Promise((done) => between.listen(0, "127.0.0.1", done));
const { port } = between.address();
const address = `http://127.0.0.1:${port}`;
writeFileSync(place("host.json"), JSON.stringify({ schema: "lattice.host.v1", origin: address, port, token, token_policy: "required" }));

let ended = 1;
try {
  const { packs } = await call("GET", "/api/packs");
  const { rights } = packs.find((pack) => pack.manifest.id === PACK);
  await call("POST", "/api/packs/install", { pack: PACK });
  await call("POST", `/api/packs/installed/${PACK}/enable`, { rights });
  const variables = { LATTICEAI_HOST_DISCOVERY: place("host.json"), LATTICE_SMOKE: address, LATTICE_SMOKE_OUTSIDE: place("outside.txt") };
  const options = [
    place("work"), `--user-data-dir=${place("user")}`, `--extensions-dir=${place("none")}`,
    `--extensionDevelopmentPath=${place("extension")}`, `--extensionTestsPath=${place("steps.cjs")}`,
    "--use-mock-keychain", "--use-inmemory-secretstorage", "--disable-workspace-trust", "--disable-telemetry", "--disable-updates", "--skip-welcome", "--skip-release-notes", "--new-window", "--remote-debugging-port=0",
  ];
  const { ELECTRON_RUN_AS_NODE: _, ...env } = process.env;
  const editor = spawn(code, options, { env: { ...env, ...variables }, stdio: "ignore" });
  const limit = setTimeout(() => editor.kill(), 120_000);
  const over = new Promise((gone) => editor.on("exit", gone));
  await front();
  await over;
  clearTimeout(limit);
  ended = done === Object.keys(steps).length ? 0 : 1;
  if (ended === 0) console.log(`VS Code extension: ${reports.length} reports checked by the running app`);
} finally {
  between.close();
  between.closeAllConnections();
  rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
process.exit(ended);
