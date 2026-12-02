#!/usr/bin/env node
import { existsSync, statSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const args = process.argv.slice(2);
const version = args[0];
if (!version) {
  console.error("usage: node scripts/validate_release_artifacts.mjs <version> [--assets-dir DIR] [--require-vsix] [--require-tgz] [--dmg-only] [--windows-only]");
  process.exit(1);
}

const dirIdx = args.indexOf("--assets-dir");
const assetsDir = dirIdx >= 0 ? args[dirIdx + 1] : null;
const dmgOnly = args.includes("--dmg-only");
const windowsOnly = args.includes("--windows-only");
const requireVsix = args.includes("--require-vsix");
const requireTgz = args.includes("--require-tgz");

function mustExist(filePath) {
  if (!existsSync(filePath) || statSync(filePath).size === 0) {
    console.error(`missing or empty release artifact: ${filePath}`);
    process.exit(1);
  }
  console.log(`verified artifact: ${filePath} (${statSync(filePath).size} bytes)`);
}

if (dmgOnly) {
  const dir = assetsDir || path.join("src-tauri", "target", "release", "bundle", "dmg");
  mustExist(path.join(dir, `Lattice AI_${version}_aarch64.dmg`));
} else if (windowsOnly) {
  const dir = assetsDir || path.join("src-tauri", "target", "release", "bundle");
  mustExist(path.join(dir, `Lattice AI_${version}_x64-setup.exe`));
  mustExist(path.join(dir, `Lattice AI_${version}_x64_en-US.msi`));
} else {
  const base = assetsDir || "dist";
  mustExist(path.join(base, `ltcai-${version}-py3-none-any.whl`));
  mustExist(path.join(base, `ltcai-${version}.tar.gz`));
  if (requireVsix) mustExist(path.join(base, `ltcai-${version}.vsix`));
  if (requireTgz) mustExist(assetsDir ? path.join(assetsDir, `ltcai-${version}.tgz`) : `ltcai-${version}.tgz`);
}
