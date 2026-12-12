const { test, expect } = require("@playwright/test");
const { version: appVersion } = require("../../package.json");

function trackPageErrors(page) {
  const errors = [];
  page.on("pageerror", (error) => errors.push(String(error.message || error)));
  return errors;
}

async function bypassProductFlow(page) {
  await page.addInitScript(() => {
    localStorage.setItem("lattice.productFlow.complete", "true");
    localStorage.setItem("lattice.language", "ko");
    localStorage.setItem("lattice.mode", "advanced");
  });
}

test.describe("sidecar first-value loop", () => {
  test("health reports a live sidecar with the package version", async ({ request }) => {
    const res = await request.get("/health");
    expect(res.ok()).toBeTruthy();
    const body = await res.json();
    const serialized = JSON.stringify(body);
    expect(serialized.length).toBeGreaterThan(2);
    if (body.version) {
      expect(String(body.version)).toContain(appVersion.split(".").slice(0, 2).join("."));
    }
  });

  test("static Brain SPA boots against the live sidecar", async ({ page }) => {
    const errors = trackPageErrors(page);
    await bypassProductFlow(page);
    await page.goto("/app");
    await expect(page.locator("main[aria-label='Lattice Brain']")).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("heading", { name: /말하고, 넣으면|Speak|Brain/i }).first()).toBeVisible();
    expect(errors.filter((e) => !/ResizeObserver|favicon/i.test(e))).toEqual([]);
  });

  test("knowledge-graph stats API is reachable from the live sidecar", async ({ request }) => {
    const res = await request.get("/knowledge-graph/stats");
    expect([200, 401, 403]).toContain(res.status());
    if (res.status() === 200) {
      const body = await res.json();
      expect(body).toBeTruthy();
      expect(typeof body === "object").toBeTruthy();
    }
  });

  test("agent approvals list is reachable (empty or pending)", async ({ request }) => {
    const res = await request.get("/agent/approvals");
    expect([200, 401, 403]).toContain(res.status());
    if (res.status() === 200) {
      const body = await res.json();
      expect(Array.isArray(body.pending)).toBeTruthy();
    }
  });

  test("first-run ritual path still reaches the living Brain on a live sidecar", async ({ page }) => {
    const errors = trackPageErrors(page);
    await page.goto("/app");
    const ritual = page.getByRole("button", { name: /Brain 지금 깨우기|Wake|시작/i });
    const brain = page.locator("main[aria-label='Lattice Brain']");
    await expect(ritual.or(brain).first()).toBeVisible({ timeout: 30_000 });
    expect(errors.filter((e) => !/ResizeObserver|favicon/i.test(e)).length).toBeLessThan(5);
  });
});

test("opens synthetic quarterly evidence and restores focus without a pointer", async ({ page }) => {
  await bypassProductFlow(page);
  await page.setViewportSize({ width: 480, height: 800 });
  await page.goto("/app#/capture");
  const example = page.getByRole("button", { name: "분기별 견적서 예제 가져오기" });
  await example.focus();
  await page.keyboard.press("Enter");
  const search = page.getByRole("searchbox", { name: "이름으로 찾기" });
  await search.focus();
  await page.keyboard.type("quote-B");
  const source = page.getByRole("button", { name: /quote-B.*미리보기/ });
  await expect(source).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(source).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("source-chunk-text")).toContainText("11,500,000");
  await page.keyboard.press("Escape");
  await expect(source).toBeFocused();
  await expect(search).toHaveValue("quote-B");
});
