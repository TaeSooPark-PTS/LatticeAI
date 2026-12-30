#!/usr/bin/env node

const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { cachedHost, target } = require("../scripts/host_assets.cjs");
const root = path.resolve(__dirname, "..");
const managedVenv = process.env.LTCAI_NPM_VENV || path.join(os.homedir(), ".ltcai", "npm-python");
const managedPython = process.platform === "win32"
  ? path.join(managedVenv, "Scripts", "python.exe")
  : path.join(managedVenv, "bin", "python");
const hostName = process.platform === "win32" ? "lattice-host.exe" : "lattice-host";
const WORKER_MODULE = "latticeai.worker_app";
function applyExtraPath() {
  const extra = process.env.LATTICEAI_EXTRA_PATH;
  if (!extra) return;
  const sep = path.delimiter;
  const current = (process.env.PATH || "").split(sep).filter(Boolean);
  for (const item of extra.split(sep).filter(Boolean).reverse()) {
    const expanded = item.replace(/^~(?=$|\/|\\)/, os.homedir());
    if (fs.existsSync(expanded) && !current.includes(expanded)) current.unshift(expanded);
  }
  process.env.PATH = current.join(sep);
}

function runSyncDetailed(cmd, args, options = {}) {
  const result = spawnSync(cmd, args, { stdio: "inherit", ...options });
  return {
    ok: result.status === 0 && !result.error,
    status: result.status,
    signal: result.signal,
    error: result.error || null,
  };
}

function runSync(cmd, args, options = {}) {
  return runSyncDetailed(cmd, args, options).ok;
}

function formatBootstrapFailure(step, detail, venvDir = managedVenv) {
  const cause = detail.error
    ? detail.error.message
    : detail.signal
      ? `terminated by signal ${detail.signal}`
      : `exit code ${detail.status ?? "unknown"}`;
  const cleanCmd = process.platform === "win32"
    ? `rmdir /s /q "${venvDir}"`
    : `rm -rf "${venvDir}"`;
  return [
    `[LTCAI] Python worker bootstrap failed during ${step} (${cause}).`,
    "  Recovery steps:",
    `  1. Remove any partial environment and retry: ${cleanCmd}`,
    "  2. Verify network/proxy access or point to a working Python via PYTHON=/path/to/python3 (or LATTICEAI_WORKER_PYTHON).",
    "  3. To launch without the optional Python MLX worker, set LATTICEAI_WORKER_MODE=disabled or LTCAI_SKIP_NPM_BOOTSTRAP=1.",
  ].join("\n");
}

function canImport(python, moduleName) {
  const result = spawnSync(python, ["-c", `import ${moduleName}`], { stdio: "ignore" });
  return result.status === 0;
}

function ensureManagedPython() {
  if (process.env.LTCAI_SKIP_NPM_BOOTSTRAP === "1") return null;
  if (!fs.existsSync(managedPython)) {
    fs.mkdirSync(path.dirname(managedVenv), { recursive: true });
    const bootstrap = process.env.PYTHON || "python3";
    console.log(`[LTCAI] Creating Python environment at ${managedVenv}`);
    const created = runSyncDetailed(bootstrap, ["-m", "venv", managedVenv]);
    if (!created.ok) {
      console.error(formatBootstrapFailure("venv creation", created, managedVenv));
      return null;
    }
  }

  if (!canImport(managedPython, "fastapi")) {
    const requirements = path.join(root, "requirements.txt");
    if (!fs.existsSync(requirements)) {
      console.error(`[LTCAI] Missing ${requirements}. The npm package is incomplete and cannot start the Python worker.`);
      process.exit(1);
    }
    console.log("[LTCAI] Installing Python dependencies. This can take a few minutes on first run.");
    const upgraded = runSyncDetailed(managedPython, ["-m", "pip", "install", "--upgrade", "pip"]);
    if (!upgraded.ok) {
      console.error(formatBootstrapFailure("pip upgrade", upgraded, managedVenv));
      process.exit(1);
    }
    const installed = runSyncDetailed(managedPython, ["-m", "pip", "install", "-r", requirements]);
    if (!installed.ok) {
      console.error(formatBootstrapFailure("pip dependency install", installed, managedVenv));
      process.exit(1);
    }
  }

  return managedPython;
}

function workerCandidates() {
  const localPython = process.platform === "win32" ? ["Scripts", "python.exe"] : ["bin", "python"];
  return [
    process.env.LATTICEAI_WORKER_PYTHON, process.env.LTCAI_PYTHON, managedPython,
    path.join(root, ".venv", ...localPython), path.join(root, "venv", ...localPython),
    process.env.PYTHON, "python3", "python",
  ].filter(Boolean);
}

function existingWorkerPython() {
  for (const python of workerCandidates()) {
    if (canImport(python, WORKER_MODULE)) return python;
  }
  return null;
}

function mlxRequested(env) {
  return ["LATTICEAI_ENABLE_MLX", "LTCAI_ENABLE_MLX"].some((key) => ["1", "true", "yes"].includes(String(env[key] || "").trim().toLowerCase()));
}

function workerPlan(env, platform = process.platform, arch = process.arch) {
  if (env.LATTICEAI_WORKER_PYTHON) return "pinned";
  if (platform !== "darwin" || arch !== "arm64") return "native-only";
  return mlxRequested(env) ? "install" : "reuse";
}

function prepareWorker(env) {
  const plan = workerPlan(env);
  if (plan === "pinned") return;
  if (plan === "native-only") {
    env.LATTICEAI_WORKER_MODE ||= "disabled";
    return;
  }
  const found = existingWorkerPython() || (plan === "install" ? ensureManagedPython() : null);
  if (found) {
    env.PYTHONPATH = [root, env.PYTHONPATH].filter(Boolean).join(path.delimiter);
    env.LATTICEAI_WORKER_PYTHON = absoluteInterpreter(found);
  } else {
    env.LATTICEAI_WORKER_MODE ||= "disabled";
  }
}

function isExecutableFile(filePath, platform = process.platform) {
  try {
    const stat = fs.statSync(filePath);
    if (!stat.isFile()) return false;
    if (platform === "win32") return true;
    fs.accessSync(filePath, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function findHostInPath(env = process.env, platform = process.platform) {
  const rawPath = env.PATH || env.Path || "";
  if (!rawPath) return null;
  const dirs = rawPath.split(path.delimiter).map((entry) => entry.trim().replace(/^"|"$/g, "")).filter(Boolean);
  const names = platform === "win32"
    ? (() => {
        const exts = (env.PATHEXT || ".EXE;.CMD;.BAT;.COM")
          .split(";")
          .map((ext) => ext.trim())
          .filter(Boolean);
        return ["lattice-host.exe", ...exts.map((ext) => `lattice-host${ext.toLowerCase()}`), ...exts.map((ext) => `lattice-host${ext}`)];
      })()
    : ["lattice-host"];
  const uniqueNames = [...new Set(names)];
  for (const dir of dirs) {
    for (const name of uniqueNames) {
      const candidate = path.join(dir, name);
      if (isExecutableFile(candidate, platform)) return candidate;
    }
  }
  return null;
}

function whichHost(env = process.env, platform = process.platform) {
  const tool = platform === "win32" ? "where" : "which";
  const result = spawnSync(tool, ["lattice-host"], { encoding: "utf8", env });
  if (result.status === 0 && !result.error) {
    const found = String(result.stdout || "").split(/\r?\n/).map((line) => line.trim()).find(Boolean);
    if (found && fs.existsSync(found)) return found;
  }
  return findHostInPath(env, platform);
}

function existingHostBinary() {
  const pinned = process.env.LATTICEAI_HOST_BIN || process.env.LTCAI_HOST;
  if (pinned) {
    if (fs.existsSync(pinned)) return path.resolve(pinned);
    console.error(`[LTCAI] Configured host does not exist: ${pinned}`);
    process.exit(1);
  }
  const home = os.homedir();
  const platformKey = `${process.platform}-${process.arch}`;
  const custom = path.join(home, ".ltcai", "bin", hostName);
  if (fs.existsSync(custom)) return custom;
  const managed = cachedHost(root, target(platformKey), require("../package.json").version);
  if (managed) return managed;
  const candidates = [
    path.join(root, "bin", hostName),
    path.join(root, "rust", "target", "release", hostName),
    path.join(root, "rust", "target", "debug", hostName),
    path.join(root, "src-tauri", "target", "release", hostName),
    path.join(root, "src-tauri", "target", "debug", hostName),
    home ? path.join(home, ".cargo", "bin", hostName) : null,
    process.platform !== "win32" ? path.join("/opt/homebrew/bin", hostName) : null,
    process.platform !== "win32" ? path.join("/usr/local/bin", hostName) : null,
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  return whichHost();
}

function ensureHostBinary() {
  const existing = existingHostBinary();
  if (existing) return existing;
  if (process.env.LTCAI_SKIP_HOST_BUILD === "1") {
    console.error("[LTCAI] lattice-host binary not found and LTCAI_SKIP_HOST_BUILD=1.");
    process.exit(1);
  }
  const manifest = path.join(root, "rust", "Cargo.toml");
  if (!fs.existsSync(manifest)) {
    console.error(
      "[LTCAI] lattice-host binary not found. Install or restore lattice-host:\n" +
      "  1. Re-run postinstall: node \"" + path.join(root, "scripts", "postinstall.mjs") + "\" (or npm rebuild ltcai),\n" +
      "  2. Download the Desktop App or lattice-host from GitHub Releases into ~/.ltcai/bin/lattice-host (or set LATTICEAI_HOST_BIN), or\n" +
      "  3. Build with Rust: cargo install --git https://github.com/TaeSooPark-PTS/LatticeAI lattice-host"
    );
    process.exit(1);
  }
  console.error("[LTCAI] Building lattice-host (cargo build -p lattice-host)...");
  if (!runSync("cargo", ["build", "--locked", "-p", "lattice-host", "--features", "reqwest/json"], { cwd: path.join(root, "rust") })) {
    console.error("[LTCAI] cargo build -p lattice-host failed.");
    process.exit(1);
  }
  const built = path.join(root, "rust", "target", "debug", hostName);
  if (!fs.existsSync(built)) {
    console.error(`[LTCAI] build succeeded but ${built} is missing.`);
    process.exit(1);
  }
  return built;
}

function needsWorker(args, env) {
  if (args[0] && args[0] !== "serve" && !args[0].startsWith("-")) return false;
  if (args.some((arg) => ["--no-spawn", "-h", "--help", "-V", "--version"].includes(arg))) return false;
  const modes = [];
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === "--worker-mode") modes.push(args[index + 1]);
    if (args[index].startsWith("--worker-mode=")) modes.push(args[index].slice("--worker-mode=".length));
    if (args[index] === "--worker-cmd" || args[index].startsWith("--worker-cmd=")) return false;
  }
  return (modes.at(-1) ?? env.LATTICEAI_WORKER_MODE?.trim().toLowerCase()) !== "disabled"
    && !env.LATTICEAI_DESKTOP_BACKEND_CMD;
}

function launchHost(args) {
  const bin = ensureHostBinary();
  if (needsWorker(args, process.env)) prepareWorker(process.env);
  const child = spawn(bin, args, { stdio: "inherit" });
  const signals = ["SIGINT", "SIGTERM"];
  const handlers = signals.map((signal) => () => child.kill(signal));
  signals.forEach((signal, i) => process.on(signal, handlers[i]));
  return new Promise((resolve) => {
    child.once("error", (err) => {
      console.error(`[LTCAI] failed to launch lattice-host (${bin}): ${err.message}`);
      resolve(1);
    });
    child.once("exit", (code, signal) => resolve(code ?? (signal === "SIGINT" ? 130 : 143)));
  }).finally(() => signals.forEach((signal, i) => process.off(signal, handlers[i])));
}

function absoluteInterpreter(python) {
  const probe = spawnSync(python, ["-c", "import sys; print(sys.executable)"], { encoding: "utf8" });
  const resolved = probe.status === 0 ? String(probe.stdout || "").trim() : "";
  return resolved && fs.existsSync(resolved) ? resolved : python;
}

async function run(args) {
  if (args[0] === "pair-browser") {
    try {
      require("./browser-host.cjs").install(args[1]);
      return 0;
    } catch (error) {
      console.error(error.message);
      return 1;
    }
  }
  applyExtraPath();
  return launchHost(args);
}

if (require.main === module) {
  run(process.argv.slice(2)).then((code) => { process.exitCode = code; });
}

module.exports = { run, workerPlan, needsWorker, formatBootstrapFailure, findHostInPath, whichHost };
