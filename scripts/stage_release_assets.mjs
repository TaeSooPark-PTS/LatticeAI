#!/usr/bin/env node
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const [command, version, tag, assetsDir] = process.argv.slice(2);
if (!command || !version || !tag || !assetsDir) {
  console.error("usage: node scripts/stage_release_assets.mjs <stage-windows|prepare-core|fetch|upload> <version> <tag> <dir>");
  process.exit(1);
}

function sha256File(filePath) {
  const hash = createHash("sha256");
  hash.update(readFileSync(filePath));
  return hash.digest("hex");
}

function writeChecksums(dir) {
  const entries = readdirSync(dir)
    .filter((name) => !name.endsWith(".sha256") && !name.startsWith("SHA256SUMS-") && !name.endsWith(".sig") && !name.endsWith(".pem"))
    .filter((name) => statSync(path.join(dir, name)).isFile())
    .sort();
  const lines = [];
  for (const name of entries) {
    const full = path.join(dir, name);
    const digest = sha256File(full);
    writeFileSync(`${full}.sha256`, `${digest}  ${name}\n`);
    lines.push(`${digest}  ${name}`);
  }
  writeFileSync(path.join(dir, `SHA256SUMS-${version}.txt`), `${lines.join("\n")}\n`);
}

function copyIfExists(src, destDir) {
  if (!existsSync(src)) return false;
  mkdirSync(destDir, { recursive: true });
  copyFileSync(src, path.join(destDir, path.basename(src)));
  return true;
}

if (command === "stage-windows") {
  mkdirSync(assetsDir, { recursive: true });
  const nsis = path.join("src-tauri", "target", "release", "bundle", "nsis", `Lattice AI_${version}_x64-setup.exe`);
  const msi = path.join("src-tauri", "target", "release", "bundle", "msi", `Lattice AI_${version}_x64_en-US.msi`);
  copyIfExists(nsis, assetsDir);
  copyIfExists(msi, assetsDir);
  writeChecksums(assetsDir);
} else if (command === "prepare-core") {
  mkdirSync("dist", { recursive: true });
  for (const name of [`ltcai-${version}-py3-none-any.whl`, `ltcai-${version}.tar.gz`, `ltcai-${version}.vsix`]) {
    copyIfExists(path.join(assetsDir, name), "dist");
  }
  const tgz = path.join(assetsDir, `ltcai-${version}.tgz`);
  if (existsSync(tgz)) copyFileSync(tgz, `ltcai-${version}.tgz`);
} else if (command === "fetch") {
  mkdirSync(assetsDir, { recursive: true });
  execFileSync("gh", ["release", "download", tag, "--dir", assetsDir, "--clobber"], { stdio: "inherit" });
} else if (command === "upload") {
  writeChecksums(assetsDir);
  const files = readdirSync(assetsDir)
    .filter((name) => statSync(path.join(assetsDir, name)).isFile())
    .map((name) => path.join(assetsDir, name));
  let exists = true;
  try {
    execFileSync("gh", ["release", "view", tag], { stdio: "ignore" });
  } catch {
    exists = false;
  }
  if (!exists) {
    const notesFile = path.join("docs", "releases", `RELEASE_NOTES_v${version}.md`);
    const args = ["release", "create", tag, "--title", `Lattice AI ${tag}`];
    if (existsSync(notesFile)) args.push("--notes-file", notesFile);
    else args.push("--generate-notes");
    args.push(...files);
    execFileSync("gh", args, { stdio: "inherit" });
  } else {
    execFileSync("gh", ["release", "upload", tag, "--clobber", ...files], { stdio: "inherit" });
  }
} else {
  console.error(`unknown command: ${command}`);
  process.exit(1);
}
