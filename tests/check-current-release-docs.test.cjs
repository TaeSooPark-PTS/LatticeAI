const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const repo = path.resolve(__dirname, "..");
const checker = path.join(repo, "scripts", "check_current_release_docs.mjs");

function makeFixture(mutator) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-doc-check-"));
  const files = [
    "package.json",
    "CHANGELOG.md",
    "AGENTS.md",
    "README.md",
    "README.ko.md",
    "FEATURE_STATUS.md",
    "PRIVACY.md",
    "SECURITY.md",
    "RELEASE.md",
    "RELEASE_NOTES.md",
    "docs/CHANGELOG.md",
    "docs/COMMUNITY_AND_PLUGINS.md",
    "docs/ONBOARDING.md",
    "docs/TRUST_MODEL.md",
    "docs/WHY_LATTICE.md",
    "docs/kg-schema.md",
    "vscode-extension/README.md",
    "docs/ko/AGENTS.md",
    "docs/ko/FEATURE_STATUS.md",
    "docs/ko/PRIVACY.md",
    "docs/ko/SECURITY.md",
    "docs/ko/RELEASE.md",
    "docs/ko/RELEASE_NOTES.md",
    "docs/ko/CHANGELOG.md",
    "docs/ko/COMMUNITY_AND_PLUGINS.md",
    "docs/ko/ONBOARDING.md",
    "docs/ko/TRUST_MODEL.md",
    "docs/ko/WHY_LATTICE.md",
    "docs/ko/kg-schema.md",
  ];
  for (const rel of files) {
    const dest = path.join(dir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(path.join(repo, rel), dest);
  }
  const version = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8")).version;
  const evDir = path.join(dir, "output", "release", `v${version}`);
  fs.mkdirSync(path.join(evDir, "screenshots"), { recursive: true });
  fs.mkdirSync(path.join(evDir, "gifs"), { recursive: true });
  for (const rel of [
    "SCREENSHOT_INDEX.md",
    "screenshots/01-login.png",
    "screenshots/02-recommended-models.png",
    "screenshots/03-install-load-progress.png",
    "screenshots/04-brain-chat-home.png",
    "screenshots/05-memory-graph.png",
    "screenshots/06-capture.png",
    "screenshots/07-model-library.png",
    "screenshots/08-system.png",
    "screenshots/11-knowledge-journey.png",
    "screenshots/12-review-center.png",
    "screenshots/13-chronicle.png",
    `gifs/v${version}-living-brain-walkthrough.gif`,
  ]) {
    fs.writeFileSync(path.join(evDir, rel), "");
  }
  if (mutator) mutator(dir, version);
  return dir;
}

test("check_current_release_docs catches brittle counts and stale artifacts", () => {
  const dir = makeFixture((root, version) => {
    fs.appendFileSync(path.join(root, "FEATURE_STATUS.md"), "\nRuns 1234 tests cleanly.\n");
    const releasePath = path.join(root, "RELEASE.md");
    fs.writeFileSync(releasePath, fs.readFileSync(releasePath, "utf8").replace(`ltcai-${version}.tgz`, "ltcai-0.0.1.tgz"));
    const readmePath = path.join(root, "README.ko.md");
    fs.writeFileSync(readmePath, fs.readFileSync(readmePath, "utf8").replace(`output/release/v${version}/`, "output/release/v0.0.1/"));
  });
  try {
    assert.throws(
      () => execFileSync(process.execPath, [checker, "--root", dir], { encoding: "utf8", stdio: "pipe" }),
      (err) => {
        const msg = `${err.stdout ?? ""}${err.stderr ?? ""}`;
        return msg.includes("brittle hard-coded test count")
          && msg.includes("stale artifact version reference")
          && msg.includes("README.ko.md: release media must point at");
      },
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("check_current_release_docs passes on the current repository", () => {
  const out = execFileSync(process.execPath, [checker], { cwd: repo, encoding: "utf8" });
  assert.match(out, /synchronized for/);
});
