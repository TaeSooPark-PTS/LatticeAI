import { chromium } from "playwright";
import { createHash } from "node:crypto";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

import {
  MOCK_SERVER_ENTRY,
  MOCK_SERVER_LABEL,
  mockServerFingerprint,
} from "./lib/mock_server_fingerprint.mjs";

const repoRoot = process.cwd();
const version = JSON.parse(fs.readFileSync(path.join(repoRoot, "package.json"), "utf8")).version;
const port = Number(process.env.LTCAI_RELEASE_EVIDENCE_PORT || 4936);
const baseURL = `http://127.0.0.1:${port}`;
const root =
  process.env.LTCAI_RELEASE_EVIDENCE_DIR ||
  path.join(repoRoot, "output", "release", `v${version}`);
const screenshots = path.join(root, "screenshots");
const videos = path.join(root, "videos");
const gifs = path.join(root, "gifs");
const manifestPath = path.join(repoRoot, "static", "app", "asset-manifest.json");

function assetManifestFingerprint() {
  if (!fs.existsSync(manifestPath)) {
    return null;
  }
  const body = fs.readFileSync(manifestPath);
  const stat = fs.statSync(manifestPath);
  return {
    sha256: createHash("sha256").update(body).digest("hex"),
    mtime: stat.mtime.toISOString(),
    bytes: body.length,
  };
}


function assertNotOverwritingTaggedRelease() {
  const defaultRoot = path.join(repoRoot, "output", "release", `v${version}`);
  const writingToPublished = path.resolve(root) === path.resolve(defaultRoot);
  if (!writingToPublished) {
    return;
  }

  let tagExists = false;
  try {
    execFileSync("git", ["rev-parse", "--verify", `refs/tags/v${version}`], {
      cwd: repoRoot,
      stdio: "pipe",
    });
    tagExists = true;
  } catch {
    tagExists = false;
  }
  if (!tagExists) {
    return;
  }

  console.error(
    `release evidence: git tag v${version} already exists.\n` +
      `  Refusing to overwrite ${path.relative(repoRoot, defaultRoot)}/ — that would\n` +
      `  replace the published screenshots of an already-released version with WIP UI.\n` +
      `  Bump the package version first (e.g. node scripts/run_python.mjs scripts/bump_version.py),\n` +
      `  or set LTCAI_RELEASE_EVIDENCE_DIR to a non-published path for a preview capture.`,
  );
  process.exit(1);
}

function assertLintClean() {
  console.log("release evidence: running npm run lint before capture…");
  try {
    execFileSync("npm", ["run", "lint"], {
      cwd: repoRoot,
      stdio: "inherit",
      env: { ...process.env, LTCAI_SKIP_RELEASE_EVIDENCE_BOUND: "1" },
    });
  } catch (err) {
    const code = err && typeof err === "object" && "status" in err ? err.status : 1;
    console.error(
      "release evidence: npm run lint failed — capture aborted.\n" +
        "  Fix lint (ruff / frontend / openapi / i18n gates) before release:evidence.\n" +
        `  exit status: ${code}`,
    );
    process.exit(typeof code === "number" && code !== 0 ? code : 1);
  }
}

function assertBuiltAssetsFresh() {
  const srcRoot = path.join(repoRoot, "frontend", "src");
  if (!fs.existsSync(manifestPath)) {
    console.error(
      "release evidence: static/app/asset-manifest.json 이 없습니다.\n" +
        "실행 전에 npm run build:assets 를 돌려라.",
    );
    process.exit(1);
  }
  if (!fs.existsSync(srcRoot)) {
    console.error(`release evidence: frontend/src 가 없습니다: ${srcRoot}`);
    process.exit(1);
  }

  let newestSrcMtime = 0;
  let newestSrcPath = srcRoot;
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
        continue;
      }
      if (!entry.isFile()) continue;
      const mtime = fs.statSync(full).mtimeMs;
      if (mtime > newestSrcMtime) {
        newestSrcMtime = mtime;
        newestSrcPath = full;
      }
    }
  };
  walk(srcRoot);

  const manifestMtime = fs.statSync(manifestPath).mtimeMs;
  if (newestSrcMtime > manifestMtime) {
    const rel = path.relative(repoRoot, newestSrcPath);
    console.error(
      "release evidence: frontend/src 가 static/app 빌드보다 더 새롭습니다.\n" +
        `  최신 소스: ${rel}\n` +
        `  소스 mtime:  ${new Date(newestSrcMtime).toISOString()}\n` +
        `  빌드 mtime:  ${new Date(manifestMtime).toISOString()} (static/app/asset-manifest.json)\n` +
        "실행 전에 npm run build:assets 를 돌려라.",
    );
    process.exit(1);
  }
}

function assertExistingEvidenceStillBoundToBuild() {
  const indexPath = path.join(root, "SCREENSHOT_INDEX.md");
  if (!fs.existsSync(indexPath)) return;
  const index = fs.readFileSync(indexPath, "utf8");
  const match = index.match(/asset-manifest\.sha256:\s*`?([0-9a-f]{64})`?/i);
  if (!match) {
    console.warn(
      "release evidence: existing SCREENSHOT_INDEX.md has no asset-manifest.sha256 binding.\n" +
        "  Recapture will record the current build fingerprint.",
    );
    return;
  }
  const recorded = match[1].toLowerCase();
  const current = assetManifestFingerprint();
  if (!current) return;
  if (recorded === current.sha256) return;

  const msg =
    "release evidence: SCREENSHOT_INDEX.md is bound to a different asset build.\n" +
    `  recorded sha256: ${recorded}\n` +
    `  current  sha256: ${current.sha256}\n` +
    `  current  mtime:  ${current.mtime}\n` +
    "Evidence screenshots are stale relative to static/app.";
  if (process.env.LTCAI_RELEASE_EVIDENCE_REQUIRE_BOUND === "1") {
    console.error(
      `${msg}\n  LTCAI_RELEASE_EVIDENCE_REQUIRE_BOUND=1 — refusing wipe/rebind.\n` +
        "  Unset the flag and re-run release:evidence to recapture, or restore the matching build.",
    );
    process.exit(1);
  }
  console.warn(
    `${msg}\n  Continuing: this run will wipe and rebind evidence to the current build.\n` +
      "  (Day-to-day lint still fails on stale evidence via check_release_evidence_bound.mjs.)",
  );
}

assertNotOverwritingTaggedRelease();
assertLintClean();
assertBuiltAssetsFresh();
assertExistingEvidenceStillBoundToBuild();

fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(screenshots, { recursive: true });
fs.mkdirSync(videos, { recursive: true });
fs.mkdirSync(gifs, { recursive: true });

const server = spawn(process.execPath, [MOCK_SERVER_ENTRY], {
  cwd: repoRoot,
  env: { ...process.env, LTCAI_VISUAL_PORT: String(port), LTCAI_VISUAL_BRAIN: "grown" },
  stdio: ["ignore", "pipe", "pipe"],
});

async function waitForServer() {
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${baseURL}/health`);
      if (res.ok) return;
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  throw new Error(`visual server did not start on ${baseURL}`);
}

async function shot(page, name, options = {}) {
  await page.waitForTimeout(120);
  await page.screenshot({ path: path.join(screenshots, name), fullPage: true, ...options });
}

async function preloadRouteChunks(page) {
  const chunks = [
    ...new Set(fs.readFileSync(manifestPath, "utf8").match(/assets\/[A-Za-z0-9_-]+\.js/g) ?? []),
  ];
  if (!chunks.length) {
    throw new Error(`release evidence: no route chunks found in ${manifestPath}`);
  }
  const loaded = await page.evaluate(async (names) => {
    const entry = document.querySelector('script[type="module"][src]');
    if (!entry) return 0;
    const base = new URL(entry.src, location.href).href.replace(/assets\/[^/]+$/, "");
    let done = 0;
    await Promise.all(
      names.map(
        (name) =>
          new Promise((resolve) => {
            const link = document.createElement("link");
            link.rel = "modulepreload";
            link.crossOrigin = "anonymous";
            link.href = base + name;
            link.onload = () => {
              done += 1;
              resolve();
            };
            link.onerror = () => resolve();
            document.head.appendChild(link);
          }),
      ),
    );
    return done;
  }, chunks);
  if (loaded === 0) {
    throw new Error(
      `release evidence: preloaded 0 of ${chunks.length} route chunks — the ` +
        "walkthrough would record the loading fallback instead of the screens",
    );
  }
  await page.waitForTimeout(250);
  return { loaded, total: chunks.length };
}

async function main() {
  await waitForServer();

  const browser = await chromium.launch({
    headless: true,
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  const context = await browser.newContext({
    viewport: { width: 1440, height: 920 },
    recordVideo: { dir: videos, size: { width: 1280, height: 818 } },
  });
  const page = await context.newPage();
  page.setDefaultTimeout(15000);

  await page.addInitScript(() => {
    if (!sessionStorage.getItem("lattice.releaseEvidence.cleared")) {
      localStorage.removeItem("lattice.productFlow.complete");
      localStorage.removeItem("lattice.productFlow.user");
      localStorage.setItem("lattice.language", "ko");
      localStorage.setItem("lattice.mode", "basic");
      sessionStorage.setItem("lattice.releaseEvidence.cleared", "true");
    }
  });

  await page.goto(`${baseURL}/app`, { waitUntil: "networkidle" });
  const korean = page.getByRole("button", { name: "한국어" });
  if (await korean.count()) {
    await korean.click();
  }
  await page.getByRole("button", { name: "Brain 지금 깨우기" }).click();
  await page.getByText("이 Brain의 주인을 정합니다.").waitFor();
  await shot(page, "01-login.png");

  await page.getByPlaceholder(/You|나/).fill("Codex");
  await page.getByPlaceholder("you@local").fill("codex@local");
  await page.getByPlaceholder("로컬 Brain 비밀번호").fill("Lattice123");
  await page.getByRole("button", { name: "내 Brain 시작하기" }).click();
  await page.getByText("추천대로 시작하세요.").waitFor();
  await shot(page, "02-recommended-models.png");

  await page.getByRole("button", { name: "추천으로 바로 시작" }).click();
  await page.getByText("모델을 준비하고 시작합니다.").waitFor();
  await page.getByRole("button", { name: "준비하고 시작하기" }).click();
  await page.waitForTimeout(180);
  await shot(page, "03-install-load-progress.png", { animations: "disabled" });
  await page.locator("main[aria-label='Lattice Brain']").waitFor();
  await shot(page, "04-brain-chat-home.png");

  const preload = await preloadRouteChunks(page);
  console.log(
    `release evidence: preloaded ${preload.loaded}/${preload.total} route chunks ` +
      "so the walkthrough records screens, not the loading fallback",
  );

  await page.goto(`${baseURL}/app#/knowledge-graph`, { waitUntil: "networkidle" });
  const brain3d = page.locator("[data-testid='brain-graph-3d']");
  await brain3d.locator("canvas").waitFor();
  const rendering = await brain3d.evaluate((host) => ({
    nodes: Number(host.getAttribute("data-nodes")),
    context: Boolean(host.querySelector("canvas")?.getContext("webgl2")),
  }));
  if (!rendering.context || rendering.nodes < 100) {
    throw new Error(
      `release evidence: the 3D Brain did not render (webgl=${rendering.context}, nodes=${rendering.nodes})`,
    );
  }
  await brain3d.evaluate((host) => host.scrollIntoView({ block: "center" }));
  await page.waitForTimeout(1800);
  await shot(page, "05-memory-graph.png", { timeout: 90000 });

  await page.goto(`${baseURL}/app#/capture`, { waitUntil: "networkidle" });
  await page.locator("h1.page-title", { hasText: "어떤 자료를 기억할까요?" }).waitFor();
  await shot(page, "06-capture.png");

  await page.goto(`${baseURL}/app#/models`, { waitUntil: "networkidle" });
  await page.locator("h1.page-title", { hasText: "Lattice가 사용할 AI를 선택하세요." }).waitFor();
  await shot(page, "07-model-library.png");

  await page.goto(`${baseURL}/app#/settings`, { waitUntil: "networkidle" });
  await page.locator("h1.page-title", { hasText: "Lattice를 내 방식에 맞게 설정하세요." }).waitFor();
  await shot(page, "08-system.png");

  await page.goto(`${baseURL}/app#/runs`, { waitUntil: "networkidle" });
  await page.locator("h1.page-title").waitFor();
  await page.getByText("내 승인 기다리는 중").first().waitFor();
  await shot(page, "09-automation-runs.png");

  await page.goto(`${baseURL}/app#/admin/users`, { waitUntil: "networkidle" });
  await page.waitForTimeout(250);
  await shot(page, "10-admin-console.png");

  await page.goto(`${baseURL}/app#/pipeline`, { waitUntil: "networkidle" });
  const journeyList = page.getByRole("list", { name: "자료가 기억이 되는 3단계" });
  await journeyList.waitFor();
  const journeyCard = page
    .locator(".capture-secondary-column > *")
    .filter({ has: journeyList })
    .first();
  await page.waitForTimeout(120);
  await journeyCard.screenshot({ path: path.join(screenshots, "11-knowledge-journey.png") });

  await page.goto(`${baseURL}/app#/review`, { waitUntil: "networkidle" });
  await page.getByText(/Review Center|리뷰 센터|검토함/).first().waitFor();
  const rawError = page.getByText(/not valid JSON|Unexpected token/);
  if (await rawError.count()) {
    throw new Error("Review Center release evidence contains a raw API parse error");
  }
  await shot(page, "12-review-center.png");

  await page.goto(`${baseURL}/app#/chronicle`, { waitUntil: "networkidle" });
  await page.locator("h1.page-title", { hasText: "두뇌가 자라온 시간" }).waitFor();
  await page.locator(".chronicle-growth-area[d^='M']").waitFor();
  await page.getByTestId("chronicle-heatmap-cell").first().waitFor();
  await page.getByTestId("chronicle-day").waitFor();
  await shot(page, "13-chronicle.png");

  const video = page.video();
  await context.close();
  await browser.close();

  const recorded = await video.path();
  const webmTarget = path.join(videos, `v${version}-living-brain-walkthrough.webm`);
  const gifTarget = path.join(gifs, `v${version}-living-brain-walkthrough.gif`);
  if (fs.existsSync(webmTarget)) fs.unlinkSync(webmTarget);
  if (fs.existsSync(gifTarget)) fs.unlinkSync(gifTarget);
  fs.renameSync(recorded, webmTarget);
  execFileSync("ffmpeg", [
    "-y",
    "-i", webmTarget,
    "-filter_complex",
    "fps=8,scale=960:-1:flags=lanczos,split[s0][s1];" +
      "[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=sierra2_4a",
    "-loop", "0",
    gifTarget,
  ], { stdio: "ignore" });

  const fingerprint = assetManifestFingerprint();
  if (!fingerprint) {
    throw new Error("asset-manifest.json missing after capture — cannot bind evidence");
  }
  const mockFp = mockServerFingerprint(repoRoot);
  if (!mockFp) {
    throw new Error(`${MOCK_SERVER_ENTRY} missing after capture — cannot bind evidence`);
  }
  const index = `# v${version} Release Evidence

Captured from the built React/Vite app served by the release visual API on ${new Date().toISOString()}.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
\`static/app/asset-manifest.json\` **and** the mock API surface
(\`${MOCK_SERVER_LABEL}\`).
A later \`build:assets\` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: \`${fingerprint.sha256}\`
- asset-manifest.mtime: \`${fingerprint.mtime}\`
- asset-manifest.bytes: ${fingerprint.bytes}
- mock-server.sha256: \`${mockFp.sha256}\`
- mock-server.mtime: \`${mockFp.mtime}\`
- mock-server.bytes: ${mockFp.bytes}
- mock-server.files: ${mockFp.files}

## Screenshots

Run \`npm run release:evidence\` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| [01-login.png](screenshots/01-login.png) | Login |
| [02-recommended-models.png](screenshots/02-recommended-models.png) | Recommended Models |
| [03-install-load-progress.png](screenshots/03-install-load-progress.png) | Install & Load progress |
| [04-brain-chat-home.png](screenshots/04-brain-chat-home.png) | Brain Chat home |
| [05-memory-graph.png](screenshots/05-memory-graph.png) | Memory Graph |
| [06-capture.png](screenshots/06-capture.png) | Add Sources |
| [07-model-library.png](screenshots/07-model-library.png) | Model Library |
| [08-system.png](screenshots/08-system.png) | System |
| [09-automation-runs.png](screenshots/09-automation-runs.png) | Automation runs, named and status-spoken |
| [10-admin-console.png](screenshots/10-admin-console.png) | Separate Admin Console |
| [11-knowledge-journey.png](screenshots/11-knowledge-journey.png) | Material-to-memory steps |
| [12-review-center.png](screenshots/12-review-center.png) | Automation Review Center |
| [13-chronicle.png](screenshots/13-chronicle.png) | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to \`videos/\` and \`gifs/\` next to this index for local review. They are not committed; regenerate them with \`npm run release:evidence\` from the release tag.
`;
  const digestIndex = index.replace(/\[([^\]]+\.png)\]\(screenshots\/[^)]+\)/g, (_, file) => {
    const hash = createHash("sha256").update(fs.readFileSync(path.join(screenshots, file))).digest("hex");
    return [file, hash].join(" ");
  });
  fs.writeFileSync(path.join(root, "SCREENSHOT_INDEX.md"), digestIndex);

  const after = assetManifestFingerprint();
  if (!after || after.sha256 !== fingerprint.sha256) {
    console.error(
      "release evidence: asset-manifest.json changed during capture.\n" +
        `  bound:    ${fingerprint.sha256}\n` +
        `  current:  ${after ? after.sha256 : "(missing)"}\n` +
        "Rebuild was not stable — delete evidence and re-run after a single build:assets.",
    );
    process.exit(1);
  }
  console.log(
    `release evidence bound to asset-manifest sha256=${fingerprint.sha256.slice(0, 12)}… mtime=${fingerprint.mtime}`,
  );
}

try {
  await main();
} finally {
  server.kill();
}
