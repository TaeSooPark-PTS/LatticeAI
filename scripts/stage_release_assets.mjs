#!/usr/bin/env node
import { coreNames, inspect, normalizeDownloadedReleaseNames, signHosts, validateBundle } from "./release_files.mjs";
import { absoluteLinks } from "./release_notes.mjs";
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, appendFileSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";

const [command, version, tag, assetsDir] = process.argv.slice(2);
if (!/^\d+\.\d+\.\d+$/.test(version) || tag !== `v${version}` || !assetsDir) {
  throw Error("Expected command, X.Y.Z, matching vX.Y.Z tag and assets directory");
}

function writeChecksums(dir) {
  const entries = readdirSync(dir)
    .filter((name) => !name.endsWith(".sha256") && !name.startsWith("SHA256SUMS-") && !name.endsWith(".sig") && !name.endsWith(".pem"))
    .filter((name) => statSync(path.join(dir, name)).isFile())
    .sort();
  const lines = [];
  for (const name of entries) {
    const full = path.join(dir, name);
    const digest = inspect(full).sha256;
    writeFileSync(`${full}.sha256`, `${digest}  ${name}\n`);
    lines.push(`${digest}  ${name}`);
  }
  writeFileSync(path.join(dir, `SHA256SUMS-${version}.txt`), `${lines.join("\n")}\n`);
}

function copyRequired(src, destDir) {
  inspect(src);
  mkdirSync(destDir, { recursive: true });
  copyFileSync(src, path.join(destDir, path.basename(src)));
}

if (command === "sign-hosts") {
  signHosts(assetsDir, version, process.env.HOST_PRIVATE_KEY, process.env.HOST_PUBLIC_KEY);
} else if (command === "stage-windows") {
  mkdirSync(assetsDir, { recursive: true });
  const nsis = path.join("src-tauri", "target", "release", "bundle", "nsis", `Lattice AI_${version}_x64-setup.exe`);
  const msi = path.join("src-tauri", "target", "release", "bundle", "msi", `Lattice AI_${version}_x64_en-US.msi`);
  copyRequired(nsis, assetsDir);
  copyRequired(msi, assetsDir);
  writeChecksums(assetsDir);
} else if (command === "prepare-core") {
  validateBundle(assetsDir, version, process.env.HOST_PUBLIC_KEY);
  for (const name of coreNames(version)) {
    copyRequired(path.join(assetsDir, name), name.endsWith(".tgz") ? "." : "dist");
  }
} else if (command === "fetch") {
  mkdirSync(assetsDir, { recursive: true });
  execFileSync("gh", ["release", "download", tag, "--dir", assetsDir, "--clobber"], { stdio: "inherit" });
  normalizeDownloadedReleaseNames(assetsDir, version);
  validateBundle(assetsDir, version, process.env.HOST_PUBLIC_KEY);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, "need_macos_dmg=false\n");
} else if (command === "upload") {
  validateBundle(assetsDir, version, process.env.HOST_PUBLIC_KEY);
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
    const source = `docs/releases/RELEASE_NOTES_v${version}.md`;
    const args = ["release", "create", tag, "--verify-tag", "--title", `Lattice AI ${tag}`];
    if (existsSync(source)) {
      const notes = absoluteLinks(readFileSync(source, "utf8"), { repo: process.env.GITHUB_REPOSITORY, tag, file: source });
      const notesFile = path.join(mkdtempSync(path.join(os.tmpdir(), "lattice-notes-")), "notes.md");
      writeFileSync(notesFile, notes);
      args.push("--notes-file", notesFile);
    } else args.push("--generate-notes");
    args.push(...files);
    execFileSync("gh", args, { stdio: "inherit" });
  } else {
    execFileSync("gh", ["release", "upload", tag, "--clobber", ...files], { stdio: "inherit" });
  }
} else {
  console.error(`unknown command: ${command}`);
  process.exit(1);
}
