#!/usr/bin/env node
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PLUGINS = path.join(ROOT, "plugins");
const SOURCES = ["cc", "cmake", "occt-sys", "z3-src", "z3-sys"];
const LINK = { "rustc-link-lib": "libs", "rustc-link-search": "search" };

export function lockedSources(lock, names = SOURCES) {
  const entries = lock.split("[[package]]").map(block => Object.fromEntries(
    [...block.matchAll(/^(name|version|checksum) = "([^"]+)"$/gm)].map(([, key, value]) => [key, value])));
  return names.flatMap(name => {
    const found = entries.filter(entry => entry.name === name);
    if (!found.length) throw Error(`plugins/Cargo.lock has no ${name}`);
    return found.map(entry => `${name} ${entry.version} ${entry.checksum}`);
  });
}

export function cacheKey(lock, compiler, host, script) {
  const sum = createHash("sha256").update(JSON.stringify([lockedSources(lock), compiler, host, script])).digest("hex");
  return `pack-cpp-${host}-${sum.slice(0, 32)}`;
}

export function buildProfiles(manifest) {
  const found = manifest.split(/^(?=\[)/m).filter(section => section.startsWith("[profile.")).map(section => section.trim());
  if (!found.length) throw Error("plugins/Cargo.toml has no build profile");
  return found;
}

export function linkFacts(output) {
  const facts = { libs: [], search: [], metadata: {} };
  for (const line of output.split("\n")) {
    const [, key, value] = line.match(/^cargo::?([\w-]+)=(.*)$/) ?? [];
    if (!key || key.startsWith("rerun-if-") || key === "warning") continue;
    if (LINK[key]) facts[LINK[key]].push(value.trim());
    else if (key.startsWith("rustc-")) throw Error(`cannot hand on ${key}`);
    else if (key !== "root") facts.metadata[key] = value.trim();
  }
  if (!facts.libs.length || !facts.search.length) throw Error("the build script of z3-sys linked nothing");
  return facts;
}

export function overrideConfig(host, facts, folder) {
  const values = [
    ["rustc-link-lib", facts.libs],
    ["rustc-link-search", [`native=${path.join(folder, "z3")}`]],
    ...Object.entries(facts.metadata),
  ];
  return `[target.${host}.z3]\n${values.map(([key, value]) => `${key} = ${JSON.stringify(value)}`).join("\n")}\n`;
}

const read = (command, args) => execFileSync(command, args, { encoding: "utf8" });
const hostTarget = () => read("rustc", ["-vV"]).match(/^host: (.+)$/m)[1];

function build(folder, target) {
  const host = hostTarget();
  const run = spawnSync("cargo", ["build", "--locked", "--release", "--target", host, "--target-dir", target,
    "--package", "smt-z3-pack", "--package", "cad-step-pack", "--message-format", "json"],
  { cwd: PLUGINS, encoding: "utf8", maxBuffer: 256 << 20, stdio: ["ignore", "pipe", "inherit"] });
  if (run.status !== 0) throw Error("the packs with C++ libraries do not build");
  const messages = run.stdout.split("\n").filter(line => line.startsWith("{")).map(line => JSON.parse(line))
    .filter(message => message.reason === "build-script-executed");
  const ran = name => {
    const found = messages.find(message => RegExp(`[#/]${name}[@#]`).test(message.package_id));
    if (!found) throw Error(`the build script of ${name} did not run`);
    return found;
  };
  const place = path.dirname(ran("z3-sys").out_dir);
  const said = [path.join(place, "run", "stdout"), path.join(place, "output")].find(existsSync);
  if (!said) throw Error("Cargo kept no output of the build script of z3-sys");
  const facts = linkFacts(readFileSync(said, "utf8"));
  if (facts.search.length !== 1) throw Error("z3-sys names more than one folder");
  const occt = path.resolve(ran("cad-kernel").linked_paths[0].replace(/^native=/, ""), "..");
  if (!existsSync(path.join(occt, "include"))) throw Error("OpenCASCADE is not where its build puts it");
  mkdirSync(folder, { recursive: true });
  cpSync(facts.search[0].replace(/^native=/, ""), path.join(folder, "z3"), { recursive: true });
  for (const part of ["include", "lib"]) cpSync(path.join(occt, part), path.join(folder, "occt", part), { recursive: true });
  for (const part of ["z3", "occt/lib"]) {
    const archives = readdirSync(path.join(folder, part)).filter(name => name.endsWith(".a"));
    read("strip", ["-S", ...archives.map(name => path.join(folder, part, name))]);
  }
  writeFileSync(path.join(folder, "z3.json"), JSON.stringify(facts));
}

function use(folder, env) {
  const facts = JSON.parse(readFileSync(path.join(folder, "z3.json"), "utf8"));
  const home = env.CARGO_HOME || path.join(os.homedir(), ".cargo");
  mkdirSync(home, { recursive: true });
  appendFileSync(path.join(home, "config.toml"), `\n${overrideConfig(hostTarget(), facts, folder)}`);
  appendFileSync(env.GITHUB_ENV, `LATTICE_OCCT_DIR=${path.join(folder, "occt")}\n`);
}

function main([command, folder, target], env) {
  if (command === "key" && !folder) {
    const lock = readFileSync(path.join(PLUGINS, "Cargo.lock"), "utf8");
    const recipe = [readFileSync(fileURLToPath(import.meta.url), "utf8"), ...buildProfiles(readFileSync(path.join(PLUGINS, "Cargo.toml"), "utf8"))].join("\n");
    const compiler = [read("c++", ["--version"]), read("rustc", ["-vV"])].join("\n");
    console.log(`key=${cacheKey(lock, compiler, hostTarget(), recipe)}`);
  } else if (command === "build" && folder && target) {
    build(path.resolve(folder), path.resolve(target));
  } else if (command === "use" && folder && env.GITHUB_ENV) {
    use(path.resolve(folder), env);
  } else {
    throw Error("usage: pack_cpp.mjs key | build <folder> <target folder> | use <folder>, the last one in GitHub Actions");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2), process.env);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
