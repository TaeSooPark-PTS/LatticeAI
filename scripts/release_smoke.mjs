import { accessSync, constants, existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function fail(message) {
  console.error(message);
  process.exit(1);
}

function smokeStaticAssets(version) {
  const manifestPath = path.join(repoRoot, "static", "app", "asset-manifest.json");
  if (!existsSync(manifestPath)) {
    fail(`missing static manifest: ${manifestPath}`);
  }
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  if (manifest.version !== version) {
    fail(`static manifest version ${JSON.stringify(manifest.version)} != ${JSON.stringify(version)}`);
  }
  const requiredPaths = new Set(["/static/app/index.html"]);
  for (const value of Object.values(manifest.assets ?? {})) {
    requiredPaths.add(String(value));
  }
  const missing = [];
  for (const staticPath of requiredPaths) {
    const rel = staticPath.startsWith("/static/") ? staticPath.slice("/static/".length) : staticPath;
    const fullPath = path.join(repoRoot, "static", rel);
    if (!existsSync(fullPath) || !statSync(fullPath).isFile()) {
      missing.push(staticPath);
    }
  }
  if (missing.length > 0) {
    fail(`static manifest references missing files: ${missing.join(", ")}`);
  }
  console.log(`static asset smoke ok: ${requiredPaths.size} files`);
}

function isExecutableFile(filePath) {
  try {
    if (!statSync(filePath).isFile()) {
      return false;
    }
    accessSync(filePath, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function smokeMacosTauri(version) {
  const dmg = path.join(
    repoRoot,
    "src-tauri",
    "target",
    "release",
    "bundle",
    "dmg",
    `Lattice AI_${version}_aarch64.dmg`,
  );
  const app = path.join(
    repoRoot,
    "src-tauri",
    "target",
    "release",
    "bundle",
    "macos",
    "Lattice AI.app",
  );
  const macosDir = path.join(app, "Contents", "MacOS");
  let executable = path.join(macosDir, "Lattice AI");
  if (!existsSync(executable) && existsSync(macosDir)) {
    const candidate = readdirSync(macosDir)
      .map((entry) => path.join(macosDir, entry))
      .find((entryPath) => isExecutableFile(entryPath));
    if (candidate) {
      executable = candidate;
    }
  }
  const missing = [dmg, app, executable].filter((target) => !existsSync(target));
  if (missing.length > 0) {
    fail(`missing Tauri artifact(s): ${missing.join(", ")}`);
  }
  console.log(`Tauri artifact smoke ok: ${path.basename(dmg)}`);
}

const args = process.argv.slice(2);
const version = args.find((arg) => !arg.startsWith("--"));
if (!version) {
  fail("usage: node scripts/release_smoke.mjs <version> [--static-only | --macos-tauri]");
}
const staticOnly = args.includes("--static-only");
const macosTauri = args.includes("--macos-tauri") || !staticOnly;

smokeStaticAssets(version);
if (macosTauri) {
  smokeMacosTauri(version);
}
