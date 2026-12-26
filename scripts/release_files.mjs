import { createPrivateKey, sign } from "node:crypto";
import { lstatSync, readFileSync, readdirSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import assets from "./host_assets.cjs";

export const coreNames = v => [`ltcai-${v}-py3-none-any.whl`, `ltcai-${v}.tar.gz`, `ltcai-${v}.vsix`, `ltcai-${v}.tgz`];
export const windowsNames = v => [`Lattice AI_${v}_x64-setup.exe`, `Lattice AI_${v}_x64_en-US.msi`];
export const dmgName = v => `Lattice AI_${v}_aarch64.dmg`;

export function normalizeDownloadedReleaseNames(dir, version) {
  const canonical = new Set([...windowsNames(version), dmgName(version)].flatMap(name => [name, `${name}.sha256`]));
  for (const name of readdirSync(dir)) {
    const restored = name.replace(`Lattice.AI_${version}_`, `Lattice AI_${version}_`);
    if (restored !== name && canonical.has(restored)) {
      renameSync(path.join(dir, name), path.join(dir, restored));
    }
  }
}

export function inspect(file) {
  const stat = lstatSync(file);
  if (!stat.isFile() || !stat.size) throw Error(`Invalid or empty artifact: ${file}`);
  return { size: stat.size, sha256: assets.digest(readFileSync(file)) };
}

function inventory(dir, version) {
  const file = name => inspect(path.join(dir, name));
  const program = ({ assetName }) => ({ assetName, ...file(assetName) });
  const hosts = assets.targets.map(asset => ({ key: asset.key, ...program(asset), helpers: asset.helpers.map(program) }));
  const core = coreNames(version).map(name => ({ name, ...file(name) }));
  return { version, hosts, core };
}

export function signHosts(dir, version, privateKey, pem) {
  const manifest = inventory(dir, version);
  const bytes = Buffer.from(JSON.stringify(manifest) + "\n");
  const signature = sign(null, bytes, createPrivateKey(privateKey));
  assets.verifyManifest(bytes, signature, pem, version);
  const name = path.join(dir, assets.manifestName(version));
  writeFileSync(name, bytes);
  writeFileSync(name + ".sig", signature);
  for (const entry of manifest.hosts.flatMap(assets.programs)) {
    writeFileSync(path.join(dir, entry.assetName + ".sha256"), `${entry.sha256}  ${entry.assetName}\n`);
  }
}

function verifyHosts(dir, version, pem) {
  const name = path.join(dir, assets.manifestName(version));
  const bytes = readFileSync(name);
  assets.verifyManifest(bytes, readFileSync(name + ".sig"), pem, version);
  const expected = inventory(dir, version);
  if (!bytes.equals(Buffer.from(JSON.stringify(expected) + "\n"))) throw Error("Release files differ from signed manifest");
  for (const { assetName, sha256 } of expected.hosts.flatMap(assets.programs)) {
    if (readFileSync(path.join(dir, assetName + ".sha256"), "utf8") !== `${sha256}  ${assetName}\n`) {
      throw Error(`Bad checksum for ${assetName}`);
    }
  }
}

export function validateBundle(dir, version, pem, assemble = false) {
  verifyHosts(dir, version, pem);
  const manifest = assets.manifestName(version);
  const files = [...coreNames(version), ...windowsNames(version), dmgName(version),
    ...assets.assetNames, manifest, manifest + ".sig"].sort();
  const sums = `SHA256SUMS-${version}.txt`;
  const allowed = new Set([sums, ...files, ...files.map(name => name + ".sha256")]);
  const present = new Set(readdirSync(dir));
  for (const name of present) {
    if (!allowed.has(name) || !lstatSync(path.join(dir, name)).isFile()) throw Error(`Unexpected release file: ${name}`);
  }
  let content = "";
  for (const name of files) {
    const full = path.join(dir, name);
    const line = `${inspect(full).sha256}  ${name}\n`;
    const sidecar = full + ".sha256";
    if (assemble && !present.has(name + ".sha256")) writeFileSync(sidecar, line, { flag: "wx" });
    if (readFileSync(sidecar, "utf8") !== line) throw Error(`Checksum mismatch for ${name}`);
    content += line;
  }
  const file = path.join(dir, sums);
  if (assemble) writeFileSync(file, content);
  if (readFileSync(file, "utf8") !== content) throw Error("Invalid SHA256SUMS");
}
