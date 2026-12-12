#!/usr/bin/env node
import path from "node:path";
import { coreNames, dmgName, inspect, validateBundle, windowsNames } from "./release_files.mjs";

const [version, ...args] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error("Expected release version X.Y.Z");
const has = flag => args.includes(flag);
function value(flag) {
  if (!has(flag)) return null;
  const arg = args[args.indexOf(flag) + 1];
  if (!arg || arg.startsWith("--")) throw Error(`Missing value for ${flag}`);
  return arg;
}

const dir = value("--assets-dir");
const bundle = path.join("src-tauri", "target", "release", "bundle");
const dmg = has("--dmg-only");
const windows = has("--windows-only");
if (dmg || has("--require-dmg")) inspect(path.join(dir || path.join(bundle, "dmg"), dmgName(version)));
if (windows || has("--require-windows")) {
  for (const name of windowsNames(version)) {
    inspect(path.join(dir || path.join(bundle, name.endsWith(".msi") ? "msi" : "nsis"), name));
  }
}
if (!dmg && !windows) {
  const [wheel, source, vsix, tgz] = coreNames(version);
  for (const name of [wheel, source, ...(has("--require-vsix") ? [vsix] : [])]) inspect(path.join(dir || "dist", name));
  if (has("--require-tgz")) inspect(path.join(dir || ".", tgz));
}
const output = value("--assemble-sha256sums") || value("--sha256sums");
if (output || has("--require-hosts")) {
  if (!dir || (output && path.resolve(output) !== path.resolve(dir, `SHA256SUMS-${version}.txt`))) {
    throw Error("Expected versioned checksums inside assets directory");
  }
  validateBundle(dir, version, process.env.HOST_PUBLIC_KEY, has("--assemble-sha256sums"));
}
