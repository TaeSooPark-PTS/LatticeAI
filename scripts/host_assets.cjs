const { createHash, createPublicKey, verify } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const runners = Object.freeze({
  "darwin-arm64": "macos-latest",
  "darwin-x64": "macos-15-intel",
  "linux-x64": "ubuntu-24.04",
  "linux-arm64": "ubuntu-24.04-arm",
  "win32-x64": "windows-latest",
});

function target(key) {
  if (!Object.hasOwn(runners, key)) return null;
  const ext = key.startsWith("win32-") ? ".exe" : "";
  return { key, assetName: `lattice-host-${key}${ext}`, binaryName: `lattice-host${ext}` };
}

const targets = Object.keys(runners).map(target);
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
  for (const { key, assetName } of targets) {
    const entry = manifest.hosts.find(item => item.key === key);
    if (entry?.assetName !== assetName || !Number.isSafeInteger(entry.size) || entry.size <= 0
      || !/^[a-f0-9]{64}$/.test(entry.sha256)) throw Error(`Invalid host entry for ${key}`);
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
    const stat = fs.lstatSync(file);
    fs.accessSync(file, fs.constants.X_OK);
    if (stat.isFile() && stat.size === entry.size && digest(fs.readFileSync(file)) === entry.sha256) return file;
  } catch {
    return null;
  }
  return null;
}

module.exports = { target, targets, digest, manifestName, publicKey, cacheDir, verifyManifest, cachedHost };

if (require.main === module) {
  console.log(JSON.stringify(targets.map(asset => ({ ...asset, runner: runners[asset.key] }))));
}
