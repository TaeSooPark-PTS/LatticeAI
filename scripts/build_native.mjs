import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assets from "./host_assets.cjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const rust = path.join(root, "rust");
const built = path.join(rust, "target", "dist-small");
const crates = Object.freeze({
  "lattice-egressd": "lattice-egress",
  "lattice-control": "lattice-computer",
  "lattice-inputguard": "lattice-computer",
});
const pinned = Object.freeze({ "lattice-egressd": "LATTICE_EGRESSD_SHA256" });

const run = (command, args, options = {}) => execFileSync(command, args, { cwd: root, stdio: "inherit", ...options });
const stem = ({ binaryName }) => path.parse(binaryName).name;

function buildHelpers(asset) {
  const names = asset.helpers.map(stem);
  const packages = [...new Set(names.map(name => crates[name]))].flatMap(name => ["-p", name]);
  run("cargo", ["build", "--locked", "--profile", "dist-small", ...packages, ...names.flatMap(name => ["--bin", name])], { cwd: rust });
  const env = { ...process.env };
  for (const helper of asset.helpers) {
    const file = path.join(built, helper.binaryName);
    if (process.platform === "darwin") {
      const identity = process.env.APPLE_SIGNING_IDENTITY || "-";
      const official = identity === "-" ? [] : ["--options", "runtime", "--timestamp"];
      run("codesign", ["--force", ...official, "--sign", identity, file]);
    }
    const variable = pinned[stem(helper)];
    // WHY: the host refuses a helper whose bytes changed after this, so nothing may sign it again.
    if (variable) env[variable] = assets.digest(readFileSync(file));
  }
  return env;
}

function host(asset) {
  const env = buildHelpers(asset);
  run("cargo", ["build", "--locked", "--release", "-p", "lattice-host", "--bin", "lattice-host"], { cwd: rust, env });
  copyFileSync(path.join(rust, "target", "release", asset.binaryName), path.join(root, asset.assetName));
  for (const helper of asset.helpers) copyFileSync(path.join(built, helper.binaryName), path.join(root, helper.assetName));
}

function desktop(asset, args) {
  const env = buildHelpers(asset);
  const folder = path.join(root, "src-tauri", "helpers");
  rmSync(folder, { recursive: true, force: true });
  mkdirSync(folder, { recursive: true });
  for (const helper of asset.helpers) {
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
