const { createHash, createPublicKey, verify } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { gunzipSync, gzipSync } = require("node:zlib");

const runners = Object.freeze({
  "darwin-arm64": "macos-latest",
  "linux-x64": "ubuntu-24.04",
  "linux-arm64": "ubuntu-24.04-arm",
  "win32-x64": "windows-latest",
});

const helperPrograms = Object.freeze({
  "darwin-arm64": ["lattice-egressd", "lattice-pluginhostd", "lattice-control", "lattice-inputguard", "lattice-inferd"],
  "linux-x64": ["lattice-egressd", "lattice-pluginhostd", "lattice-control", "lattice-inputguard", "lattice-inferd"],
  "linux-arm64": ["lattice-egressd", "lattice-pluginhostd", "lattice-control", "lattice-inputguard", "lattice-inferd"],
  "win32-x64": ["lattice-egressd", "lattice-control", "lattice-inputguard"],
});

const packTargets = new Set(["darwin-arm64", "linux-x64", "linux-arm64"]);
const packEnding = ".latticepack";

function target(key) {
  if (!Object.hasOwn(runners, key)) return null;
  const ext = key.startsWith("win32-") ? ".exe" : "";
  const program = name => ({ assetName: `${name}-${key}${ext}`, binaryName: `${name}${ext}` });
  const helpers = (helperPrograms[key] ?? []).map(program);
  if (packTargets.has(key)) helpers.push({ assetName: `lattice-packs-${key}.shelf`, binaryName: "packs.shelf", packs: true });
  return { key, ...program("lattice-host"), helpers };
}

function makeShelf(folder) {
  const files = fs.readdirSync(folder).filter(name => name.endsWith(packEnding)).sort().map(name => {
    const bytes = gzipSync(fs.readFileSync(path.join(folder, name)), { level: 9 });
    return { name, bytes };
  });
  const head = Buffer.from(JSON.stringify(files.map(({ name, bytes }) => ({ name, size: bytes.length }))) + "\n");
  return Buffer.concat([head, ...files.map(({ bytes }) => bytes)]);
}

function openShelf(shelf, folder) {
  const end = shelf.indexOf(10);
  if (end < 0) throw Error("Invalid pack shelf");
  fs.mkdirSync(folder, { recursive: true });
  let at = end + 1;
  for (const { name, size } of JSON.parse(shelf.subarray(0, end))) {
    if (!/^[a-z0-9-]+\.latticepack$/.test(name) || !Number.isSafeInteger(size) || size <= 0 || at + size > shelf.length) {
      throw Error("Invalid pack shelf entry");
    }
    fs.writeFileSync(path.join(folder, name), gunzipSync(shelf.subarray(at, at + size)));
    at += size;
  }
  if (at !== shelf.length) throw Error("Invalid pack shelf size");
}

const targets = Object.keys(runners).map(target);
const programs = asset => [asset, ...asset.helpers];
const assetNames = targets.flatMap(asset => programs(asset).map(program => program.assetName));
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const manifestName = version => `lattice-hosts-${version}.json`;
const publicKey = root => fs.readFileSync(path.join(root, "scripts", "host-public.pem"));
const cacheDir = (root, key, version) => path.join(root, "bin", "native", key, version);

function verifyManifest(bytes, signature, pem, version) {
  const key = createPublicKey(pem);
  if (key.asymmetricKeyType !== "ed25519" || !verify(null, bytes, key, signature)) {
    throw Error("Invalid host manifest signature");
  }
  const manifest = JSON.parse(bytes);
  if (manifest.version !== version || !Array.isArray(manifest.hosts) || manifest.hosts.length !== targets.length) {
    throw Error("Invalid host manifest version or target count");
  }
  for (const asset of targets) {
    const entry = manifest.hosts.find(item => item.key === asset.key);
    if ((entry?.helpers ?? []).length !== asset.helpers.length || !programs(asset).every((program, index) => {
      const file = index === 0 ? entry : entry.helpers[index - 1];
      return file?.assetName === program.assetName && Number.isSafeInteger(file.size) && file.size > 0
        && /^[a-f0-9]{64}$/.test(file.sha256);
    })) throw Error(`Invalid host entry for ${asset.key}`);
  }
  return manifest.hosts;
}

function cachedHost(root, asset, version) {
  if (!asset) return null;
  const dir = cacheDir(root, asset.key, version);
  const file = path.join(dir, asset.binaryName);
  try {
    const manifest = path.join(dir, manifestName(version));
    const entries = verifyManifest(fs.readFileSync(manifest), fs.readFileSync(manifest + ".sig"), publicKey(root), version);
    const entry = entries.find(item => item.key === asset.key);
    const intact = programs(asset).every((program, index) => {
      const expected = index === 0 ? entry : entry.helpers[index - 1];
      const installed = path.join(dir, program.binaryName);
      const stat = fs.lstatSync(installed);
      fs.accessSync(installed, fs.constants.X_OK);
      return stat.isFile() && stat.size === expected.size && digest(fs.readFileSync(installed)) === expected.sha256;
    });
    if (intact) return file;
  } catch {
    return null;
  }
  return null;
}

module.exports = { target, targets, programs, assetNames, digest, manifestName, publicKey, cacheDir, verifyManifest, cachedHost, packEnding, makeShelf, openShelf };

if (require.main === module) {
  console.log(JSON.stringify(targets.map(asset => ({ ...asset, runner: runners[asset.key] }))));
}
