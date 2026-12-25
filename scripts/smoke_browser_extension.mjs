#!/usr/bin/env node
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const [app, tokenFile] = process.argv.slice(2);
const token = tokenFile ? readFileSync(tokenFile, "utf8").trim() : "";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const home = mkdtempSync(path.join(os.tmpdir(), "lattice-extension-"));
const extension = path.join(home, "extension");
const reports = [];
const pages = {
  "/shop": '<title>Shop</title><form id="pay" action="/pay"><input name="who" value="Hana"><button>Pay</button></form>',
  "/shell": "<title>Shell</title><p>quiet</p>",
};

const listen = (handler) => new Promise((done) => {
  const server = createServer(handler).listen(0, "127.0.0.1", () => done(server));
});
const site = await listen((request, response) => {
  response.setHeader("content-type", "text/html; charset=utf-8");
  response.end(`<!doctype html>${pages[request.url] ?? ""}`);
});
const host = await listen((request, response) => {
  let body = "";
  request.on("data", (part) => { body += part; });
  request.on("end", async () => {
    let answer = JSON.stringify({ checked: true, usable: true, outcome: "kept", kept: 1 });
    if (app) {
      const headers = { authorization: request.headers.authorization ?? "", "content-type": "application/json" };
      const real = await fetch(app + request.url, { method: request.method, headers, body: body || undefined });
      answer = await real.text();
      response.statusCode = real.status;
    }
    if (request.method === "POST") reports.push({ path: request.url, body: JSON.parse(body), answer: JSON.parse(answer) });
    response.setHeader("content-type", "application/json");
    response.end(answer);
  });
});

async function until(what, look) {
  for (let left = 100; left > 0; left -= 1) {
    const found = await look();
    if (found) return found;
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error(`${what} did not happen; reports: ${JSON.stringify(reports).slice(0, 2_000)}`);
}

let context;
try {
  cpSync(path.join(root, "browser-extension"), extension, { recursive: true });
  const manifestPath = path.join(extension, "manifest.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  manifest.host_permissions = manifest.optional_host_permissions;
  delete manifest.optional_host_permissions;
  writeFileSync(manifestPath, JSON.stringify(manifest));

  context = await chromium.launchPersistentContext(path.join(home, "profile"), {
    channel: process.env.LATTICE_BROWSER ? undefined : "chromium", executablePath: process.env.LATTICE_BROWSER, headless: true,
    args: [`--disable-extensions-except=${extension}`, `--load-extension=${extension}`],
  });
  const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
  const address = `http://127.0.0.1:${site.address().port}`;
  const page = await context.newPage();
  await page.goto(`${address}/shop`);
  assert.equal(reports.length, 0, "nothing is sent while both switches are off");

  await worker.evaluate(([port, latticeToken]) => chrome.storage.local.set({ latticePort: port, latticeToken, latticeCheckPages: true, latticeCollectPages: true }), [host.address().port, token]);
  await page.reload();
  const seen = (title) => reports.findLast(({ path: to, body }) => to === "/api/documents/reports" && body.document?.page.title === title);
  const shop = await until("the report of a page", () => seen("Shop"));
  assert.equal(shop.body.document.sender.url, `${address}/shop`);
  assert.equal(shop.body.document.page.origin, address);
  assert.deepEqual(shop.body.document.page.forms.map((form) => form.id), ["pay"]);
  assert.doesNotMatch(JSON.stringify(shop), /Hana/);
  assert.deepEqual([shop.answer.checked, shop.answer.usable], [true, true]);
  await until("the text of the page", () => reports.some((report) => report.path === "/api/observation/browser"));

  await page.goto(`${address}/shell`);
  await until("the report of the second page", () => seen("Shell"));
  await page.evaluate(() => {
    Object.defineProperty(document, "title", { get: () => "Bank" });
    globalThis.origin = "https://bank.example";
    document.body.insertAdjacentHTML("beforeend", '<div class="xterm">$ </div>');
  });
  const shell = await until("the report of a terminal", () => {
    const report = seen("Shell");
    return report?.body.document.page.places.includes("terminal") && report;
  });
  assert.equal(shell.body.document.page.origin, address, "a page cannot change what the extension reads");
  if (app) {
    assert.deepEqual(shell.answer.places, ["terminal"]);
    const lie = structuredClone(shop.body);
    lie.document.page.origin = "https://bank.example";
    const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
    const told = await fetch(`${app}/api/documents/reports`, { method: "POST", headers, body: JSON.stringify(lie) });
    assert.equal((await told.json()).usable, false, "the app refuses a page that claims another address");
  }

  await worker.evaluate(() => chrome.storage.local.set({ latticeCheckPages: false, latticeCollectPages: false }));
  const sent = reports.length;
  await page.goto(`${address}/shop`);
  await page.waitForTimeout(1_000);
  assert.equal(reports.length, sent, "nothing is sent after both switches are off");
  console.log(`browser extension: ${reports.length} reports checked${app ? " by the running app" : ""} in ${context.browser()?.version() ?? "the browser"}`);
} finally {
  await context?.close();
  site.close();
  host.close();
  rmSync(home, { recursive: true, force: true });
}
