#!/usr/bin/env node
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_RELEASE_BASE = "https://github.com/TaeSooPark-PTS/LatticeAI/releases/download";

export function resolveReleaseAsset(platform = process.platform, arch = process.arch, version = "") {
  const ext = platform === "win32" ? ".exe" : "";
  const supported = new Set(["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64"]);
  const key = `${platform}-${arch}`;
  if (!supported.has(key)) return null;
  const assetName = `lattice-host-${key}${ext}`;
  const base = (process.env.LTCAI_RELEASE_BASE_URL || DEFAULT_RELEASE_BASE).replace(/\/+$/, "");
  const tag = version.startsWith("v") ? version : `v${version}`;
  return {
    key,
    assetName,
    binaryName: platform === "win32" ? "lattice-host.exe" : "lattice-host",
    url: `${base}/${tag}/${assetName}`,
    checksumUrl: `${base}/${tag}/${assetName}.sha256`,
  };
}

export function parseChecksumText(raw) {
  const first = String(raw || "").trim().split(/\s+/)[0] || "";
  return /^[0-9a-f]{64}$/i.test(first) ? first.toLowerCase() : null;
}

export function sha256Buffer(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

export function verifyBufferChecksum(buffer, expectedHex) {
  const normalized = parseChecksumText(expectedHex);
  if (!normalized) return false;
  return sha256Buffer(buffer) === normalized;
}

function packageVersion() {
  try {
    const pkg = JSON.parse(readFileSync(path.join(REPO_ROOT, "package.json"), "utf8"));
    return String(pkg.version || "").trim();
  } catch {
    return "";
  }
}

export async function installHostBinary({ fetchImpl = globalThis.fetch, env = process.env } = {}) {
  if (env.LTCAI_SKIP_POSTINSTALL === "1" || env.CI === "true") {
    return { status: "skipped", reason: "env" };
  }
  if (existsSync(path.join(REPO_ROOT, "rust", "Cargo.toml"))) {
    return { status: "skipped", reason: "source-checkout" };
  }
  const version = packageVersion();
  const asset = resolveReleaseAsset(process.platform, process.arch, version);
  if (!asset) {
    console.warn(`[LTCAI] No prebuilt lattice-host asset for ${process.platform}-${process.arch}. Build with: cargo install --git https://github.com/TaeSooPark-PTS/LatticeAI lattice-host`);
    return { status: "unsupported" };
  }
  const destDir = path.join(REPO_ROOT, "bin", "native", asset.key);
  const destPath = path.join(destDir, asset.binaryName);
  const homePath = path.join(os.homedir(), ".ltcai", "bin", asset.binaryName);
  if (existsSync(destPath) || existsSync(homePath)) {
    return { status: "present", path: existsSync(destPath) ? destPath : homePath };
  }
  if (typeof fetchImpl !== "function") {
    return { status: "skipped", reason: "no-fetch" };
  }
  try {
    const [binRes, sumRes] = await Promise.all([fetchImpl(asset.url), fetchImpl(asset.checksumUrl)]);
    if (!binRes.ok || !sumRes.ok) {
      console.warn(
        `[LTCAI] Could not download prebuilt ${asset.assetName} (HTTP ${binRes.status}/${sumRes.status}). ` +
        `Download from GitHub Releases into ~/.ltcai/bin/${asset.binaryName} or install the desktop app.`,
      );
      return { status: "unavailable", httpStatus: binRes.status };
    }
    const binBytes = Buffer.from(await binRes.arrayBuffer());
    const sumText = await sumRes.text();
    if (!verifyBufferChecksum(binBytes, sumText)) {
      console.warn(`[LTCAI] SHA-256 verification failed for ${asset.assetName}; refusing to install.`);
      return { status: "checksum-mismatch" };
    }
    mkdirSync(destDir, { recursive: true });
    const tmpPath = `${destPath}.tmp`;
    writeFileSync(tmpPath, binBytes);
    if (process.platform !== "win32") chmodSync(tmpPath, 0o755);
    renameSync(tmpPath, destPath);
    console.log(`[LTCAI] Installed verified ${asset.assetName} -> ${destPath}`);
    return { status: "installed", path: destPath };
  } catch (error) {
    try {
      unlinkSync(`${destPath}.tmp`);
    } catch {
      void 0;
    }
    console.warn(`[LTCAI] Skipping prebuilt lattice-host download (${error?.message || "network error"}).`);
    return { status: "error" };
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  installHostBinary().catch(() => {
    process.exitCode = 0;
  });
}
