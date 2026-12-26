import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import assets from "../host_assets.cjs";

export const pause = ms => new Promise(done => setTimeout(done, ms));

const freePort = () => new Promise((done, failed) => {
  const server = createServer().on("error", failed).listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});

export async function startApp(root, settings = {}) {
  const asset = assets.target(`${process.platform}-${process.arch}`);
  const place = mkdtempSync(path.join(os.tmpdir(), "lattice-app-"));
  const [bin, home, agent] = ["bin", "home", "agent"].map(name => path.join(place, name));
  for (const folder of [bin, home, agent]) mkdirSync(folder);
  cpSync(path.join(root, asset.assetName), path.join(bin, asset.binaryName));
  for (const helper of asset.helpers) {
    const file = path.join(root, helper.assetName);
    if (helper.packs) assets.openShelf(readFileSync(file), path.join(bin, "packs"));
    else cpSync(file, path.join(bin, helper.binaryName));
  }
  const port = await freePort();
  const { LD_LIBRARY_PATH } = process.env;
  const libraries = LD_LIBRARY_PATH ? { LD_LIBRARY_PATH } : {};
  const host = spawn(path.join(bin, asset.binaryName), ["serve", "--port", String(port)], {
    cwd: place, stdio: ["ignore", "ignore", "pipe"],
    env: { ...libraries, PATH: process.env.PATH, HOME: home, TMPDIR: os.tmpdir(), LATTICEAI_DATA_DIR: path.join(place, "data"), LATTICEAI_WORKER: "off", LATTICEAI_AGENT_ROOT: agent, ...settings },
  });
  let log = "";
  host.stderr.on("data", part => { log = (log + part).slice(-20000); });
  const known = path.join(home, ".ltcai", "host.json");
  for (let tries = 0; !existsSync(known) && tries < 300; tries += 1) await pause(100);
  if (!existsSync(known)) throw Error(`the program did not start: ${log}`);
  const { token } = JSON.parse(readFileSync(known, "utf8"));

  const request = (method, route, body) => fetch(`http://127.0.0.1:${port}${route}`, {
    method, body: body && JSON.stringify(body), headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
  });
  async function call(method, route, body) {
    const answer = await request(method, route, body);
    const text = await answer.text();
    if (!answer.ok) throw Error(`${method} ${route}: ${answer.status} ${text}`);
    return text ? JSON.parse(text) : null;
  }
  async function upload(name, text) {
    const answer = await fetch(`http://127.0.0.1:${port}/upload/document`, {
      method: "POST", body: text, headers: { authorization: `Bearer ${token}`, "content-type": "application/octet-stream", "x-filename": name },
    });
    if (!answer.ok) throw Error(`upload ${name}: ${answer.status} ${await answer.text()}`);
  }
  async function install(id) {
    const { packs } = await call("GET", "/api/packs");
    const pack = packs.find(one => one.manifest.id === id);
    if (!pack) throw Error(`${id} did not come with the program`);
    await call("POST", "/api/packs/install", { pack: id });
    await call("POST", `/api/packs/installed/${id}/enable`, { rights: pack.rights });
  }
  async function run(id, action, input = {}, files = []) {
    const started = await call("POST", `/api/packs/installed/${id}/runs`, { action, input, files, locale: "ko", utc_offset_minutes: 540 });
    for (;;) {
      const { run: now, questions } = await call("GET", `/api/packs/runs/${started.run}`);
      for (const question of questions) await call("POST", `/api/packs/questions/${question.id}`, { approve: true });
      if (now.status === "done") return { ...now.result, run: started.run };
      if (now.status !== "running") throw Error(`${id} ${action}: ${JSON.stringify(now.error ?? now.status)}`);
      await pause(20);
    }
  }
  async function give(slot, name, bytes, mediaType) {
    const query = new URLSearchParams({ name, media_type: mediaType });
    const answer = await fetch(`http://127.0.0.1:${port}/api/packs/files?${query}`, {
      method: "POST", body: bytes, headers: { authorization: `Bearer ${token}`, "content-type": "application/octet-stream" },
    });
    if (!answer.ok) throw Error(`give ${name}: ${answer.status} ${await answer.text()}`);
    return { slot, file: (await answer.json()).file };
  }
  const file = async (from, index) => Buffer.from(await (await request("GET", `/api/packs/runs/${from}/files/${index}`)).arrayBuffer());
  async function stop() {
    host.kill("SIGTERM");
    await Promise.race([new Promise(done => host.once("exit", done)), pause(10000)]);
    host.kill("SIGKILL");
    rmSync(place, { recursive: true, force: true });
  }
  return { port, token, call, upload, install, give, run, file, stop, log: () => log, data: path.join(place, "data") };
}
