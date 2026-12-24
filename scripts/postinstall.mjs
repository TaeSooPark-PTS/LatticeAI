#!/usr/bin/env node
import assets from "./host_assets.cjs";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_RELEASE_BASE = "https://github.com/TaeSooPark-PTS/LatticeAI/releases/download";

export function resolveReleaseAsset(platform = process.platform, arch = process.arch, version = "", env = process.env) {
  const asset = assets.target(`${platform}-${arch}`);
  if (!asset) return null;
  const base = (env.LTCAI_RELEASE_BASE_URL || DEFAULT_RELEASE_BASE).replace(/\/+$/, "");
  const number = version.replace(/^v/, "");
  const url = `${base}/v${number}/${asset.assetName}`;
  return { ...asset, url, checksumUrl: url + ".sha256", manifestUrl: `${base}/v${number}/${assets.manifestName(number)}` };
}

export function parseChecksumText(raw) {
  const first = String(raw || "").trim().split(/\s+/)[0] || "";
  return /^[0-9a-f]{64}$/i.test(first) ? first.toLowerCase() : null;
}

export const sha256Buffer = assets.digest;

export function verifyBufferChecksum(buffer, expectedHex) {
  const normalized = parseChecksumText(expectedHex);
  if (!normalized) return false;
  return sha256Buffer(buffer) === normalized;
}

export async function installHostBinary({
  fetchImpl = globalThis.fetch, env = process.env, root = REPO_ROOT, home = os.homedir(),
  platform = process.platform, arch = process.arch,
} = {}) {
  if (env.LTCAI_SKIP_POSTINSTALL === "1" || env.CI === "true" || env.CI === "1") {
    return { status: "skipped", reason: "env" };
  }
  if (existsSync(path.join(root, "rust", "Cargo.toml"))) return { status: "skipped", reason: "source-checkout" };
  const { version } = JSON.parse(readFileSync(path.join(root, "package.json")));
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error("Invalid package version");
  const asset = resolveReleaseAsset(platform, arch, version, env);
  if (!asset) {
    console.warn(`[LTCAI] Unsupported target ${platform}-${arch}. Set LATTICEAI_HOST_BIN to a custom build.`);
    return { status: "unsupported" };
  }
  const custom = env.LATTICEAI_HOST_BIN || env.LTCAI_HOST || [
    path.join(home, ".ltcai", "bin", asset.binaryName), path.join(root, "bin", asset.binaryName),
  ].find(file => existsSync(file));
  if (custom) return { status: "custom", path: custom };
  const cached = assets.cachedHost(root, asset, version);
  if (cached) return { status: "present", path: cached };
  const dir = assets.cacheDir(root, asset.key, version);
  if (existsSync(dir)) {
    console.warn(`[LTCAI] Invalid cache at ${dir}. Move it aside and run npm rebuild ltcai.`);
    return { status: "invalid-cache" };
  }
  async function download(url) {
    const response = await fetchImpl(url, { signal: AbortSignal.timeout(120000) });
    if (!response.ok) throw Error(`HTTP ${response.status} fetching ${url}`);
    return Buffer.from(await response.arrayBuffer());
  }
  let temp;
  try {
    const pem = assets.publicKey(root);
    const manifest = await download(asset.manifestUrl);
    const signature = await download(asset.manifestUrl + ".sig");
    const entries = assets.verifyManifest(manifest, signature, pem, version);
    const entry = entries.find(item => item.key === asset.key);
    const files = [];
    for (const [index, program] of assets.programs(asset).entries()) {
      const expected = index === 0 ? entry : entry.helpers[index - 1];
      const url = asset.url.slice(0, -asset.assetName.length) + program.assetName;
      const checksum = await download(url + ".sha256");
      const bytes = await download(url);
      if (expected.size !== bytes.length || parseChecksumText(checksum) !== expected.sha256 || !verifyBufferChecksum(bytes, expected.sha256)) {
        console.warn(`[LTCAI] SHA-256 or size mismatch for ${program.assetName}`);
        return { status: "checksum-mismatch" };
      }
      files.push([program, bytes]);
    }
    mkdirSync(path.dirname(dir), { recursive: true });
    temp = mkdtempSync(dir + "-");
    const file = path.join(temp, assets.manifestName(version));
    writeFileSync(file, manifest);
    writeFileSync(file + ".sig", signature);
    for (const [program, bytes] of files) {
      writeFileSync(path.join(temp, program.binaryName), bytes, { mode: 0o755 });
      if (program.packs) assets.openShelf(bytes, path.join(temp, "packs"));
    }
    renameSync(temp, dir);
    temp = null;
    return { status: "installed", path: path.join(dir, asset.binaryName) };
  } catch (error) {
    console.warn(`[LTCAI] Host download failed (${error.message}). Retry with npm rebuild ltcai or set LATTICEAI_HOST_BIN.`);
    return { status: "error" };
  } finally {
    if (temp) rmSync(temp, { recursive: true, force: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await installHostBinary();
}
