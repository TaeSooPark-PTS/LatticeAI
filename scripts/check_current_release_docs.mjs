import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const rootFlagIndex = process.argv.indexOf("--root");
const root =
  rootFlagIndex >= 0 && process.argv[rootFlagIndex + 1]
    ? path.resolve(process.argv[rootFlagIndex + 1])
    : process.cwd();
const pkg = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
const version = pkg.version;
const releaseDir = `output/release/v${version}`;
const releaseTheme = "Spatial Intelligence Studio";
const escapedVersion = version.replaceAll(".", "\\.");

const currentReleaseFiles = [
  "ARCHITECTURE.md",
  "browser-extension/README.md",
  "docs/CI_AND_RELEASE_GATES.md",
  "docs/ko/ARCHITECTURE.md",
  "docs/ko/BROWSER_EXTENSION.md",
  "docs/ko/CI_AND_RELEASE_GATES.md",
  "README.md",
  "README.ko.md",
  "FEATURE_STATUS.md",
  "PRIVACY.md",
  "SECURITY.md",
  "docs/COMMUNITY_AND_PLUGINS.md",
  "docs/ONBOARDING.md",
  "docs/TRUST_MODEL.md",
  "docs/WHY_LATTICE.md",
  "docs/kg-schema.md",
  "vscode-extension/README.md",
  "docs/ko/FEATURE_STATUS.md",
  "docs/ko/PRIVACY.md",
  "docs/ko/SECURITY.md",
  "docs/ko/COMMUNITY_AND_PLUGINS.md",
  "docs/ko/ONBOARDING.md",
  "docs/ko/TRUST_MODEL.md",
  "docs/ko/WHY_LATTICE.md",
  "docs/ko/kg-schema.md",
];

const skipWalkDirs = new Set([
  ".git",
  ".github",
  "agent_workspace",
  "dist",
  "frontend",
  "node_modules",
  "output",
  "plugins",
  "skills",
  "target",
  "tests",
  "venv",
  ".venv",
  "__pycache__",
]);

const skipWalkRel = new Set([
  "CHANGELOG.md",
  "docs/CHANGELOG.md",
  "docs/ko/CHANGELOG.md",
  "RELEASE.md",
  "docs/ko/RELEASE.md",
  "RELEASE_NOTES.md",
  "docs/ko/RELEASE_NOTES.md",
]);

const skipRemovedCrateRel = new Set([
  "docs/PERFORMANCE.md",
  "docs/ko/PERFORMANCE.md",
]);

const staleCrateCountPattern = /\b53\s*(?:workspace\s*)?(?:crates|packages|개\s*(?:패키지|크레이트))/i;

const skipCrateCountRel = new Set([
  "docs/PERFORMANCE.md",
  "docs/ko/PERFORMANCE.md",
  "docs/SOURCE_CLEANUP_15.9.0.md",
  "docs/ko/SOURCE_CLEANUP_15.9.0.md",
]);

const removedCratePattern =
  /\b(?:lattice-core|lattice-pycompat|lattice-store|lattice-inference|lattice-resource|lattice-audit|lattice-governance-core|lattice-agent-parse|lattice-content|lattice-extract|lattice-graph-integrity|lattice-retrieval-engine|lattice-retrieval-state|lattice-hnsw|lattice-retrieval-eval|lattice-api-brain|lattice-api-memory|lattice-chat-core|lattice-jobs|lattice-memory|lattice-gateway-core|lattice-harness-support|lattice-supervisor|lattice-platform-core|lattice-platform-knowledge|lattice-platform-state|lattice-platform-tools|lattice-ingest-core|lattice-engine-sys|lattice-perf)\b(?!-[a-z])|rust\/xtask/;

function discoverActiveMarkdown(dir, relBase = "", out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (skipWalkDirs.has(entry.name)) continue;
    const rel = relBase ? `${relBase}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (rel === "docs/releases" || rel === "docs/ko/releases" || rel === "rust/fixtures") {
        continue;
      }
      discoverActiveMarkdown(path.join(dir, entry.name), rel, out);
    } else if (entry.name.endsWith(".md") && !skipWalkRel.has(rel)) {
      out.push(rel);
    }
  }
  return out;
}

const errors = [];

function read(rel) {
  return readFileSync(path.join(root, rel), "utf8");
}

function requireIncludes(rel, needle) {
  const text = read(rel);
  if (!text.includes(needle)) {
    errors.push(`${rel}: missing ${JSON.stringify(needle)}`);
  }
}

function assertNoCurrentDrift(rel) {
  const text = read(rel);
  const stale = text.match(
    new RegExp(`Current release:\\s+\\*\\*(?!${escapedVersion}\\b)[^*]+\\*\\*`, "i"),
  );
  if (stale) {
    errors.push(`${rel}: stale current-release marker ${JSON.stringify(stale[0])}`);
  }
  const staleKo = text.match(
    new RegExp(`현재 릴리스:\\s+\\*\\*(?!${escapedVersion}\\b)[^*]+\\*\\*`, "i"),
  );
  if (staleKo) {
    errors.push(`${rel}: stale KO current-release marker ${JSON.stringify(staleKo[0])}`);
  }
  for (const match of text.matchAll(/(?<!-)\bLatest\b[^\n]*\b(\d+\.\d+\.\d+)\b/gi)) {
    if (match[1] !== version) {
      errors.push(`${rel}: stale Latest version reference ${match[1]}`);
    }
  }
  if (new RegExp(`current release is\\s+\\*\\*(?!${escapedVersion}\\b)`, "i").test(text)) {
    errors.push(`${rel}: stale README current release sentence`);
  }
  const staleRef = text.match(
    new RegExp(`^>\\s*\\*\\*(?:Status|상태):\\s*(?:reference|참고(?:\\s*문서)?)\\*\\*[^\\n]*\\bv(?!${escapedVersion}\\b)\\d+\\.\\d+\\.\\d+`, "im"),
  );
  if (staleRef) {
    errors.push(`${rel}: stale reference-doc version header ${JSON.stringify(staleRef[0])}`);
  }
  if (!skipCrateCountRel.has(rel)) {
    const staleCount = text.match(staleCrateCountPattern);
    if (staleCount) {
      errors.push(`${rel}: stale pre-consolidation 53-crate count ${JSON.stringify(staleCount[0])}`);
    }
  }
  if (!skipRemovedCrateRel.has(rel)) {
    const removedMatch = text.match(removedCratePattern);
    if (removedMatch) {
      errors.push(`${rel}: stale removed crate reference ${JSON.stringify(removedMatch[0])}`);
    }
  }
}

const checkedActive = new Set();
for (const rel of currentReleaseFiles) {
  if (existsSync(path.join(root, rel))) {
    assertNoCurrentDrift(rel);
    checkedActive.add(rel);
  } else {
    errors.push(`${rel}: missing documented file`);
  }
}
for (const rel of discoverActiveMarkdown(root)) {
  if (!checkedActive.has(rel)) {
    assertNoCurrentDrift(rel);
    checkedActive.add(rel);
  }
}

for (const rel of [
  "FEATURE_STATUS.md",
  "PRIVACY.md",
  "SECURITY.md",
  "docs/ko/FEATURE_STATUS.md",
  "docs/ko/PRIVACY.md",
  "docs/ko/SECURITY.md",
]) {
  requireIncludes(rel, version);
}

const exactArtifacts = [
  `dist/ltcai-${version}-py3-none-any.whl`,
  `dist/ltcai-${version}.tar.gz`,
  `ltcai-${version}.tgz`,
  `dist/ltcai-${version}.vsix`,
  `src-tauri/target/release/bundle/dmg/Lattice AI_${version}_aarch64.dmg`,
];

for (const rel of ["RELEASE.md", "docs/ko/RELEASE.md"]) {
  const [, currentRelease = ""] = read(rel).split(/^## v(?=\d)/m, 2);
  for (const artifact of exactArtifacts) {
    if (!currentRelease.includes(artifact)) {
      errors.push(`${rel}: missing exact artifact filename ${artifact} in the latest release`);
    }
  }
  for (const match of currentRelease.matchAll(/ltcai-(\d+\.\d+\.\d+)/g)) {
    if (match[1] !== version) {
      errors.push(`${rel}: stale artifact version reference ${match[0]}`);
    }
  }
}

requireIncludes("RELEASE.md", `## v${version} — ${releaseTheme}`);
requireIncludes("docs/ko/RELEASE.md", `## v${version} — ${releaseTheme}`);
requireIncludes("docs/CHANGELOG.md", `## [${version}]`);
requireIncludes("docs/ko/CHANGELOG.md", `## [${version}]`);
requireIncludes("RELEASE_NOTES.md", `[v${version} - ${releaseTheme}]`);
requireIncludes("docs/ko/RELEASE_NOTES.md", `[v${version} - ${releaseTheme}]`);
requireIncludes("CHANGELOG.md", "starts at v8.0.0");
requireIncludes("RELEASE_NOTES.md", `13.0.0 through ${version}`);
requireIncludes("docs/ko/SECURITY.md", `${version}`);
requireIncludes("SECURITY.md", `${version.split(".").slice(0, 2).join(".")}.x (latest)`);

for (const statusDoc of ["FEATURE_STATUS.md", "docs/ko/FEATURE_STATUS.md"]) {
  const text = read(statusDoc);
  const titleMatch = text.match(/^#\s+(.+)$/m);
  if (!titleMatch || !titleMatch[1].includes(`(v${version})`)) {
    errors.push(
      `${statusDoc}: title must include (v${version}), found ${JSON.stringify(titleMatch ? titleMatch[1] : "")}`,
    );
  }
  if (/\b\d[\d,]*\s+(?:test files|tests|개 테스트)\b/i.test(text)) {
    errors.push(`${statusDoc}: brittle hard-coded test count found`);
  }
}

for (const rel of [
  "README.md",
  "README.ko.md",
  "RELEASE.md",
  "docs/ko/RELEASE.md",
  "docs/CHANGELOG.md",
  "docs/ko/CHANGELOG.md",
  "RELEASE_NOTES.md",
  "docs/ko/RELEASE_NOTES.md",
  "FEATURE_STATUS.md",
  "docs/ko/FEATURE_STATUS.md",
]) {
  const text = read(rel);
  for (const forbidden of [
    "RELEASE_NOTES_v12",
    "RELEASE_NOTES_v11",
    "RELEASE_NOTES_v10",
    "RELEASE_NOTES_v9",
    "RELEASE_NOTES_v8",
    "RELEASE_NOTES_v7",
    "output/release/v7",
    "## v12.",
    "## [12.",
    "## v11.",
    "## [11.",
    "## v7.",
    "## [7.",
  ]) {
    if (text.includes(forbidden)) {
      errors.push(`${rel}: forbidden pre-13.0 release-history reference ${forbidden}`);
    }
  }
}

for (const readmeRel of ["README.md", "README.ko.md"]) {
  const readme = read(readmeRel);
  const versionedPatterns = [
    { label: "download link", regex: /releases\/download\/v(\d+\.\d+\.\d+)/g },
    { label: "desktop artifact", regex: /Lattice[ .]AI_(\d+\.\d+\.\d+)/g },
    { label: "git clone branch", regex: /git clone --branch v(\d+\.\d+\.\d+)/g },
    { label: "release notes link", regex: /RELEASE_NOTES_v(\d+\.\d+\.\d+)\.md/g },
  ];
  for (const { label, regex } of versionedPatterns) {
    const matches = [...readme.matchAll(regex)];
    if (matches.length === 0) {
      errors.push(`${readmeRel}: missing ${label} reference for ${version}`);
    }
    for (const match of matches) {
      if (match[1] !== version) {
        errors.push(`${readmeRel}: stale ${label} version ${match[0]} (expected ${version})`);
      }
    }
  }
  const mediaRefs = [...readme.matchAll(/\]\((output\/release\/v[^)]+)\)/g)].map((m) => m[1]);
  if (mediaRefs.length === 0) {
    errors.push(`${readmeRel}: no release evidence media references found`);
  }
  for (const ref of mediaRefs) {
    if (!ref.startsWith(`${releaseDir}/`)) {
      errors.push(`${readmeRel}: release media must point at ${releaseDir}, found ${ref}`);
    }
    if (!existsSync(path.join(root, ref))) {
      errors.push(`${readmeRel}: missing release media target ${ref}`);
    }
  }
}

const evidenceRoot = path.join(root, releaseDir);
if (!existsSync(evidenceRoot)) {
  errors.push(`missing current release evidence directory ${releaseDir}`);
} else {
  for (const rel of [
    "SCREENSHOT_INDEX.md",
    "screenshots/01-login.png",
    "screenshots/02-recommended-models.png",
    "screenshots/03-install-load-progress.png",
    "screenshots/04-brain-chat-home.png",
    "screenshots/12-review-center.png",
  ]) {
    const target = path.join(evidenceRoot, rel);
    const index = path.join(evidenceRoot, "SCREENSHOT_INDEX.md");
    const recorded = rel.startsWith("screenshots/") && existsSync(index) &&
      readFileSync(index, "utf8").split("\n").some((line) =>
        line.startsWith("| " + path.basename(rel) + " ") && / [a-f0-9]{64} \|/.test(line));
    if (!existsSync(target) && !recorded) {
      errors.push(`missing current release evidence file ${releaseDir}/${rel}`);
    }
  }
}

const releaseRoot = path.join(root, "output", "release");
if (existsSync(releaseRoot)) {
  for (const entry of readdirSync(releaseRoot)) {
    if (/^v7\./.test(entry)) {
      errors.push(`pre-8.0 release evidence should not be tracked: output/release/${entry}`);
    }
  }
}

if (errors.length) {
  console.error("Current release documentation check failed:");
  for (const error of errors) {
    console.error(`- ${error}`);
  }
  process.exit(1);
}

console.log(`Current release documentation is synchronized for ${version}.`);
