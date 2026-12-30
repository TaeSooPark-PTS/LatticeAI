const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");

const {
  workerPlan,
  needsWorker,
  formatBootstrapFailure,
  findHostInPath,
  whichHost,
} = require(path.join(__dirname, "..", "bin", "ltcai.js"));

test("non Apple Silicon hosts never prepare a Python worker", () => {
  for (const [platform, arch] of [["linux", "x64"], ["win32", "x64"], ["darwin", "x64"], ["linux", "arm64"]]) {
    assert.equal(workerPlan({}, platform, arch), "native-only");
    assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "1" }, platform, arch), "native-only");
  }
});

test("Apple Silicon installs the MLX worker only when MLX is explicitly enabled", () => {
  assert.equal(workerPlan({}, "darwin", "arm64"), "reuse");
  assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "1" }, "darwin", "arm64"), "install");
  assert.equal(workerPlan({ LTCAI_ENABLE_MLX: "true" }, "darwin", "arm64"), "install");
  assert.equal(workerPlan({ LATTICEAI_ENABLE_MLX: "0" }, "darwin", "arm64"), "reuse");
});

test("a pinned interpreter is respected on every platform", () => {
  assert.equal(workerPlan({ LATTICEAI_WORKER_PYTHON: "/opt/py" }, "linux", "x64"), "pinned");
});

test("worker preparation is skipped for subcommands and explicit opt-outs", () => {
  assert.equal(needsWorker(["search", "x"], {}), false);
  assert.equal(needsWorker(["serve", "--worker-mode", "disabled"], {}), false);
  assert.equal(needsWorker(["serve"], { LATTICEAI_WORKER_MODE: "disabled" }), false);
  assert.equal(needsWorker(["serve"], {}), true);
});

test("postinstall resolves exact release assets and verifies SHA-256 digests", async () => {
  const mod = await import("../scripts/postinstall.mjs");
  const mac = mod.resolveReleaseAsset("darwin", "arm64", "15.6.0");
  assert.equal(mac.assetName, "lattice-host-darwin-arm64");
  assert.ok(mac.url.endsWith("/v15.6.0/lattice-host-darwin-arm64"));
  assert.ok(mac.checksumUrl.endsWith("/v15.6.0/lattice-host-darwin-arm64.sha256"));
  const win = mod.resolveReleaseAsset("win32", "x64", "v15.6.0");
  assert.equal(win.assetName, "lattice-host-win32-x64.exe");
  assert.equal(mod.resolveReleaseAsset("freebsd", "x64", "15.6.0"), null);

  const payload = Buffer.from("lattice-host-binary-bytes");
  const digest = mod.sha256Buffer(payload);
  assert.equal(mod.verifyBufferChecksum(payload, `${digest}  lattice-host-darwin-arm64\n`), true);
  assert.equal(mod.verifyBufferChecksum(payload, "0".repeat(64)), false);
  assert.equal(mod.verifyBufferChecksum(payload, "not-a-hex-digest"), false);

  const skipped = await mod.installHostBinary({ env: { LTCAI_SKIP_POSTINSTALL: "1" } });
  assert.equal(skipped.status, "skipped");
});

const fs = require("node:fs");
const os = require("node:os");
const crypto = require("node:crypto");
const assets = require("../scripts/host_assets.cjs");

async function releaseFixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-test-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const home = path.join(root, "home");
  const dir = path.join(root, "release");
  for (const folder of [dir, home, path.join(root, "scripts")]) fs.mkdirSync(folder);
  const version = "1.2.3";
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ version }));
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const pem = publicKey.export({ type: "spki", format: "pem" });
  fs.writeFileSync(path.join(root, "scripts", "host-public.pem"), pem);
  const release = await import("../scripts/release_files.mjs");
  const bundles = path.join(root, "bundles");
  fs.mkdirSync(bundles);
  fs.writeFileSync(path.join(bundles, "one-pack.latticepack"), "signed pack");
  const shelf = assets.makeShelf(bundles);
  for (const name of [...release.coreNames(version), ...release.windowsNames(version), release.dmgName(version),
    ...assets.assetNames]) fs.writeFileSync(path.join(dir, name), name.endsWith(".shelf") ? shelf : name);
  release.signHosts(dir, version, privateKey.export({ type: "pkcs8", format: "pem" }), pem);
  const fetchImpl = async url => new Response(fs.readFileSync(path.join(dir, path.basename(url))));
  const { installHostBinary } = await import("../scripts/postinstall.mjs");
  const install = options => installHostBinary({ root, home, env: {}, platform: "linux", arch: "x64", fetchImpl, ...options });
  return { install, dir, root, home, version, pem, release, asset: assets.target("linux-x64") };
}

test("clean home installs every target and validates offline reuse", async t => {
  const { install, root, version } = await releaseFixture(t);
  for (const asset of assets.targets) {
    const [platform, arch] = asset.key.split("-");
    const installed = await install({ platform, arch });
    assert.equal(installed.status, "installed");
    assert.equal(assets.cachedHost(root, asset, version), installed.path);
    assert.equal((await install({ platform, arch, fetchImpl: null })).status, "present");
  }
});

test("macOS installs the control helpers beside the host and refuses a changed one", async t => {
  const { install, dir, root, version } = await releaseFixture(t);
  const mac = assets.target("darwin-arm64");
  assert.deepEqual(mac.helpers.map(item => item.binaryName), ["lattice-egressd", "lattice-pluginhostd", "lattice-control", "lattice-inputguard", "lattice-inferd", "packs.shelf"]);
  assert.deepEqual(assets.target("linux-x64").helpers.map(item => item.binaryName), ["lattice-egressd", "lattice-pluginhostd", "lattice-control", "lattice-inputguard", "lattice-inferd", "packs.shelf"]);
  assert.deepEqual(assets.target("win32-x64").helpers.map(item => item.binaryName), ["lattice-egressd.exe", "lattice-control.exe", "lattice-inputguard.exe"]);
  const release = path.join(dir, mac.helpers[0].assetName);
  const original = fs.readFileSync(release);
  fs.writeFileSync(release, "x".repeat(original.length));
  assert.equal((await install({ platform: "darwin", arch: "arm64" })).status, "checksum-mismatch");
  assert.equal(fs.existsSync(assets.cacheDir(root, mac.key, version)), false);
  fs.writeFileSync(release, original);
  const installed = await install({ platform: "darwin", arch: "arm64" });
  assert.equal(installed.status, "installed");
  const beside = mac.helpers.map(item => path.join(path.dirname(installed.path), item.binaryName));
  assert.ok(beside.every(file => (fs.statSync(file).mode & 0o111) !== 0 || process.platform === "win32"));
  const packs = path.join(path.dirname(installed.path), "packs");
  assert.deepEqual(fs.readdirSync(packs), ["one-pack.latticepack"]);
  assert.equal(fs.readFileSync(path.join(packs, "one-pack.latticepack"), "utf8"), "signed pack");
  fs.writeFileSync(beside[1], "forged");
  assert.equal(assets.cachedHost(root, mac, version), null);
});

test("a pack shelf with a foreign name or a wrong size is refused", t => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-shelf-"));
  t.after(() => fs.rmSync(folder, { recursive: true, force: true }));
  const shelf = entries => Buffer.concat([Buffer.from(JSON.stringify(entries) + "\n"), Buffer.from("content")]);
  const wrong = [[{ name: "../up.latticepack", size: 7 }], [{ name: "a.sh", size: 7 }], [{ name: "a.latticepack", size: 8 }], [{ name: "a.latticepack", size: -1 }], []];
  for (const entries of wrong) assert.throws(() => assets.openShelf(shelf(entries), folder), /Invalid pack shelf/);
  assert.throws(() => assets.openShelf(Buffer.from("no head"), folder), /Invalid pack shelf/);
  assert.deepEqual(fs.readdirSync(folder), []);
});

test("stale caches are isolated and modified binaries are never replaced or selected", async t => {
  const { install, root, version, asset } = await releaseFixture(t);
  const stale = assets.cacheDir(root, asset.key, "1.2.2");
  fs.mkdirSync(stale, { recursive: true });
  fs.writeFileSync(path.join(stale, asset.binaryName), "old");
  const result = await install();
  assert.equal(result.status, "installed");
  assert.equal(fs.readFileSync(path.join(stale, asset.binaryName), "utf8"), "old");
  fs.writeFileSync(result.path, "x".repeat(asset.assetName.length));
  assert.equal(assets.cachedHost(root, asset, version), null);
  assert.equal((await install()).status, "invalid-cache");
  assert.equal(fs.readFileSync(result.path, "utf8"), "x".repeat(asset.assetName.length));
});

test("pinned and home binaries remain untouched without fetching", async t => {
  const { install, home, asset } = await releaseFixture(t);
  const file = path.join(home, ".ltcai", "bin", asset.binaryName);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, "custom");
  for (const env of [{}, { LTCAI_HOST: file }, { LATTICEAI_HOST_BIN: file }]) {
    assert.deepEqual(await install({ env, fetchImpl: null }), { status: "custom", path: file });
    assert.equal(fs.readFileSync(file, "utf8"), "custom");
  }
});

test("unsupported, offline, bad digest and forged manifest leave no host", async t => {
  const { install, dir, root, version, asset } = await releaseFixture(t);
  assert.equal((await install({ arch: "mips" })).status, "unsupported");
  assert.equal((await install({ fetchImpl: async () => { throw Error("offline"); } })).status, "error");
  fs.writeFileSync(path.join(dir, asset.assetName), "x".repeat(asset.assetName.length));
  assert.equal((await install()).status, "checksum-mismatch");
  fs.writeFileSync(path.join(dir, assets.manifestName(version) + ".sig"), "fake");
  assert.equal((await install()).status, "error");
  assert.equal(fs.existsSync(assets.cacheDir(root, asset.key, version)), false);
});

test("staging and validation reject unexpected targets, corrupted sums and modified npm archives", async t => {
  const { dir, release, version, pem } = await releaseFixture(t);
  const validate = assemble => release.validateBundle(dir, version, pem, assemble);
  validate(true);
  validate(false);
  const extra = path.join(dir, "lattice-host-unknown");
  fs.writeFileSync(extra, "x");
  assert.throws(() => validate(false), /Unexpected/);
  fs.unlinkSync(extra);
  fs.appendFileSync(path.join(dir, `SHA256SUMS-${version}.txt`), "forged");
  assert.throws(() => validate(false), /SHA256SUMS/);
  fs.appendFileSync(path.join(dir, `ltcai-${version}.tgz`), "forged");
  assert.throws(() => validate(true), /signed manifest/);
});

test("normalizeDownloadedReleaseNames restores GitHub dotted installer filenames before bundle validation", async t => {
  const { dir, release, version, pem } = await releaseFixture(t);
  release.validateBundle(dir, version, pem, true);
  for (const name of [...release.windowsNames(version), release.dmgName(version)]) {
    const dotted = name.replace(`Lattice AI_${version}_`, `Lattice.AI_${version}_`);
    fs.renameSync(path.join(dir, name), path.join(dir, dotted));
    fs.renameSync(path.join(dir, `${name}.sha256`), path.join(dir, `${dotted}.sha256`));
  }
  assert.throws(() => release.validateBundle(dir, version, pem, false), /Unexpected release file: Lattice\.AI_/);
  release.normalizeDownloadedReleaseNames(dir, version);
  release.validateBundle(dir, version, pem, false);
});

test("project dotenv cannot redirect the explicitly selected host", t => {
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-project-"));
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  fs.writeFileSync(path.join(cwd, ".env"), "LATTICEAI_HOST_BIN=missing-host\nPATH=untrusted\n");
  const output = require("node:child_process").execFileSync(process.execPath, [
    path.resolve(__dirname, "../bin/ltcai.js"), "--version",
  ], { cwd, encoding: "utf8", env: { HOME: cwd, LTCAI_HOST: process.execPath, LTCAI_SKIP_HOST_BUILD: "1" } });
  assert.equal(output.trim(), process.version);
});

test("formatBootstrapFailure reports failure cause and recovery commands", () => {
  const msg = formatBootstrapFailure("pip dependency install", { ok: false, status: 1, signal: null, error: null }, "/tmp/ltcai-venv");
  assert.match(msg, /pip dependency install/);
  assert.match(msg, /exit code 1/);
  assert.match(msg, /\/tmp\/ltcai-venv/);
  assert.match(msg, /LATTICEAI_WORKER_MODE=disabled/);
  const sigMsg = formatBootstrapFailure("venv creation", { ok: false, status: null, signal: "SIGKILL", error: null }, "/tmp/v");
  assert.match(sigMsg, /SIGKILL/);
});

test("findHostInPath and whichHost fall back to Node PATH scanning when which is unavailable", t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-path-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const binName = process.platform === "win32" ? "lattice-host.exe" : "lattice-host";
  const fakeBin = path.join(dir, binName);
  fs.writeFileSync(fakeBin, "#!/bin/sh\necho ok\n");
  if (process.platform !== "win32") fs.chmodSync(fakeBin, 0o755);
  assert.equal(findHostInPath({ PATH: dir }), fakeBin);
  assert.equal(whichHost({ PATH: dir }), fakeBin);
  assert.equal(findHostInPath({ PATH: path.join(dir, "missing") }), null);
});
