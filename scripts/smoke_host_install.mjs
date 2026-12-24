import { spawn, execFileSync } from "node:child_process";
import { generateKeyPairSync, sign } from "node:crypto";
import { once } from "node:events";
import { copyFileSync, createReadStream, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import assets from "./host_assets.cjs";

const args = process.argv.slice(2);
const localMode = args[0] === "--local-binary";
const [sourceArg, version, key] = localMode ? args.slice(1) : args;
if (key !== `${process.platform}-${process.arch}`) throw Error("Wrong runner architecture");
const asset = assets.target(key);
const programs = assets.programs(asset);
const files = [...programs.flatMap(program => [program.assetName, program.assetName + ".sha256"]), assets.manifestName(version), assets.manifestName(version) + ".sig"];
const home = mkdtempSync(path.join(tmpdir(), "ltcai-smoke-"));
let dir = sourceArg;
const stageDir = localMode ? mkdtempSync(path.join(tmpdir(), "ltcai-local-stage-")) : null;
const pubKeyPath = path.resolve("scripts", "host-public.pem");
const priorPubKey = localMode && existsSync(pubKeyPath) ? readFileSync(pubKeyPath) : null;
if (localMode) {
  dir = stageDir;
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const pubPem = publicKey.export({ type: "spki", format: "pem" });
  const staged = ({ assetName }) => {
    const source = path.join(path.dirname(sourceArg), assetName);
    const bytes = readFileSync(source);
    const sha256 = assets.digest(bytes);
    copyFileSync(source, path.join(stageDir, assetName));
    writeFileSync(path.join(stageDir, `${assetName}.sha256`), `${sha256}  ${assetName}\n`);
    return { assetName, size: bytes.length, sha256 };
  };
  const absent = ({ assetName }) => ({ assetName, size: 1, sha256: "0".repeat(64) });
  const hosts = assets.targets.map(item => {
    const describe = item.key === key ? staged : absent;
    return { key: item.key, ...describe(item), helpers: item.helpers.map(describe) };
  });
  const manifestBytes = Buffer.from(JSON.stringify({ version, hosts }, null, 2) + "\n");
  const manifestFile = assets.manifestName(version);
  writeFileSync(path.join(stageDir, manifestFile), manifestBytes);
  writeFileSync(path.join(stageDir, `${manifestFile}.sig`), sign(null, manifestBytes, privateKey));
  try {
    writeFileSync(pubKeyPath, pubPem);
    const npm = process.platform === "win32" ? "npm.cmd" : "npm";
    execFileSync(npm, ["pack", "--pack-destination", stageDir], { stdio: "inherit", shell: process.platform === "win32" });
  } finally {
    if (priorPubKey !== null) writeFileSync(pubKeyPath, priorPubKey);
    else rmSync(pubKeyPath, { force: true });
  }
}
const server = createServer((req, res) => {
  const name = files.find(file => req.url === `/v${version}/${file}`);
  if (!name) return res.writeHead(404).end();
  createReadStream(path.join(dir, name)).on("error", () => res.destroy()).pipe(res);
});
const listen = async server => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return server.address().port;
};
const env = { ...process.env, HOME: home, USERPROFILE: home, LATTICEAI_DATA_DIR: path.join(home, "data"),
  LATTICEAI_AGENT_ROOT: path.join(home, "workspace"), LTCAI_RELEASE_BASE_URL: `http://127.0.0.1:${await listen(server)}` };
for (const variable of ["CI", "LTCAI_SKIP_POSTINSTALL", "LATTICEAI_HOST_BIN", "LTCAI_HOST"]) delete env[variable];
// WHY: npm 12 runs no install script that was not approved, and this checks what ours does.
env.npm_config_dangerously_allow_all_scripts = "true";
const options = { cwd: home, env, stdio: "inherit" };
try {
  const tarball = path.resolve(dir, `ltcai-${version}.tgz`);
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  const install = spawn(npm, ["install", "--no-audit", "--no-fund", "--foreground-scripts", tarball],
    { ...options, shell: process.platform === "win32" });
  const [status] = await once(install, "exit");
  if (status !== 0) throw Error("npm install failed");
  const root = path.join(home, "node_modules", "ltcai");
  const host = assets.cachedHost(root, asset, version);
  if (!host) throw Error("No verified installed host");
  const launcher = path.join(root, "bin", "ltcai.js");
  const output = execFileSync(process.execPath, [launcher, "--version"], { cwd: home, env, encoding: "utf8" });
  if (output.trim() !== `lattice-host ${version}`) throw Error(`Wrong host version: ${output}`);
  const probe = createServer();
  const port = await listen(probe);
  probe.close();
  await once(probe, "close");
  const child = spawn(host, ["--worker-mode", "disabled", "--port", String(port)], options);
  const exited = once(child, "exit");
  try {
    let ready = false;
    for (let i = 0; i < 120 && child.exitCode === null; i++) {
      const result = await fetch(`http://127.0.0.1:${port}/host/health`, { signal: AbortSignal.timeout(1000) }).catch(() => null);
      if (result?.ok) {
        ready = true;
        break;
      }
      await delay(250);
    }
    if (!ready) throw Error("Host health check failed");
  } finally {
    child.kill("SIGTERM");
    const timer = setTimeout(() => child.kill("SIGKILL"), 10000);
    const [code, signal] = await exited;
    clearTimeout(timer);
    if (signal === "SIGKILL" || (process.platform !== "win32" && code !== 0)) throw Error("Host shutdown failed");
  }
} finally {
  server.close();
  rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  if (stageDir) rmSync(stageDir, { recursive: true, force: true, maxRetries: 3 });
}
