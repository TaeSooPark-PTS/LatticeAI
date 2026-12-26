import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assets from "./host_assets.cjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const rust = path.join(root, "rust");
const built = path.join(rust, "target", "dist-small");
const crates = Object.freeze({
  "lattice-egressd": "lattice-egress",
  "lattice-pluginhostd": "lattice-plugin-host",
  "lattice-control": "lattice-computer",
  "lattice-inputguard": "lattice-computer",
  "lattice-inferd": "lattice-inferd",
});
const pinned = Object.freeze({ "lattice-egressd": "LATTICE_EGRESSD_SHA256" });

const entitled = Object.freeze({ "lattice-pluginhostd": path.join(root, "src-tauri", "pluginhostd.entitlements") });
const packs = path.join(rust, "target", "packs");

const run = (command, args, options = {}) => execFileSync(command, args, { cwd: root, stdio: "inherit", ...options });
const stem = ({ binaryName }) => path.parse(binaryName).name;

function buildHelpers(asset, keys) {
  const programs = asset.helpers.filter(helper => !helper.packs);
  const names = programs.map(stem);
  const packages = [...new Set(names.map(name => crates[name]))].flatMap(name => ["-p", name]);
  run("cargo", ["build", "--locked", "--profile", "dist-small", ...packages, ...names.flatMap(name => ["--bin", name])], { cwd: rust, env: { ...process.env, ...keys } });
  const env = { ...process.env, ...keys };
  for (const helper of programs) {
    const file = path.join(built, helper.binaryName);
    if (process.platform === "darwin") {
      const identity = process.env.APPLE_SIGNING_IDENTITY || "-";
      const official = identity === "-" ? [] : ["--options", "runtime", "--timestamp"];
      const rights = entitled[stem(helper)] ? ["--entitlements", entitled[stem(helper)]] : [];
      run("codesign", ["--force", ...official, ...rights, "--sign", identity, file]);
    }
    const variable = pinned[stem(helper)];
    // WHY: the host refuses a helper whose bytes changed after this, so nothing may sign it again.
    if (variable) env[variable] = assets.digest(readFileSync(file));
  }
  return env;
}

function buildPacks(asset) {
  if (!asset.helpers.some(helper => helper.packs)) return {};
  const said = (command, args, cwd) => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
  const sign = args => said("cargo", ["run", "--quiet", "--locked", "--release", "-p", "lattice-plugin-api", "--example", "bundle", "--", ...args], rust);
  const listed = said("cargo", ["pack", "list"], path.join(root, "plugins")).trim().split("\n").map(line => line.split(/\s+/));
  // WHY: an experimental pack reaches nobody who did not build it on purpose.
  const usual = listed.filter(([folder, id]) => !id.startsWith("example-") && (folder !== "labs" || process.env.LATTICE_PACKS_LABS === "1"));
  const wanted = process.env.LATTICE_PACKS ? process.env.LATTICE_PACKS.split(",") : usual.map(([, id]) => id);
  const folder = mkdtempSync(path.join(os.tmpdir(), "lattice-pack-key-"));
  try {
    const key = path.join(folder, "key");
    if (process.env.LATTICE_PACKS_SIGNING_KEY) writeFileSync(key, Buffer.from(process.env.LATTICE_PACKS_SIGNING_KEY, "base64"), { mode: 0o600 });
    // WHY: without a release key each build has its own, so its host trusts only the packs made with it.
    const publicKey = /public key ([a-f0-9]{64})/.exec(sign([process.env.LATTICE_PACKS_SIGNING_KEY ? "public" : "key", key]))?.[1];
    if (!publicKey) throw Error("The pack signing key is unreadable");
    const env = { ...process.env, CARGO_PROFILE_RELEASE_STRIP: "symbols" };
    const made = execFileSync("cargo", ["pack", "build", ...wanted], { cwd: path.join(root, "plugins"), env, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
    rmSync(packs, { recursive: true, force: true });
    mkdirSync(packs, { recursive: true });
    for (const [index, staged] of made.trim().split("\n").entries()) {
      sign(["pack", key, staged, path.join(packs, wanted[index] + assets.packEnding)]);
    }
    return { LATTICE_PACKS_PUBLIC_KEY: publicKey };
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

function host(asset) {
  const env = buildHelpers(asset, buildPacks(asset));
  run("cargo", ["build", "--locked", "--release", "-p", "lattice-host", "--bin", "lattice-host"], { cwd: rust, env });
  copyFileSync(path.join(rust, "target", "release", asset.binaryName), path.join(root, asset.assetName));
  for (const helper of asset.helpers) {
    if (!helper.packs) {
      copyFileSync(path.join(built, helper.binaryName), path.join(root, helper.assetName));
      continue;
    }
    writeFileSync(path.join(root, helper.assetName), assets.makeShelf(packs));
  }
}

function desktop(asset, args) {
  const env = buildHelpers(asset, buildPacks(asset));
  const folder = path.join(root, "src-tauri", "helpers");
  const shipped = path.join(root, "src-tauri", "packs");
  for (const made of [folder, shipped]) {
    rmSync(made, { recursive: true, force: true });
    mkdirSync(made, { recursive: true });
  }
  if (env.LATTICE_PACKS_PUBLIC_KEY) cpSync(packs, shipped, { recursive: true });
  for (const helper of asset.helpers.filter(helper => !helper.packs)) {
    const file = path.join(folder, helper.binaryName);
    copyFileSync(path.join(built, helper.binaryName), file);
    chmodSync(file, 0o755);
  }
  const tauri = path.join(root, "node_modules", "@tauri-apps", "cli", "tauri.js");
  run(process.execPath, [tauri, "build", "--config", path.join("src-tauri", "helpers.conf.json"), ...args], { env });
}

const [what, ...args] = process.argv.slice(2);
const asset = assets.target(`${process.platform}-${process.arch}`);
if (!asset) throw Error(`No native programs for ${process.platform}-${process.arch}`);
if (what === "host" && args.length === 0) host(asset);
else if (what === "desktop") desktop(asset, args);
else throw Error("Usage: build_native.mjs host | desktop [tauri build options]");
