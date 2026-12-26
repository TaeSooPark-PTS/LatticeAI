const { test, expect } = require("@playwright/test");
const { WIDTHS, ROUTES, WITHOUT_TABS, collectViolations, collectScrollViolations } = require("./layout_audit");

async function audit(page, name, found) {
  const violations = await page.evaluate(collectViolations);
  violations.push(...await page.evaluate(collectScrollViolations, !WITHOUT_TABS.test(name)));
  for (const violation of violations) found.push(`${name}: ${violation}`);
}

test("the audit covers every menu path in routes.ts", () => {
  for (const path of ["brain", "capture", "memory", "chronicle", "models", "review", "settings", "meetings", "decisions", "marketplace", "network", "admin/private-vpc"]) {
    expect(ROUTES).toContain(path);
  }
  expect(ROUTES.length).toBeGreaterThanOrEqual(40);
});

for (const width of [1440, 390]) {
  test(`the page margin scrolls and a tab change starts at its panel at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await page.addInitScript(() => {
      localStorage.setItem("lattice.productFlow.complete", "true");
      localStorage.setItem("lattice.mode", "advanced");
    });
    await page.goto("/app#/settings");
    const body = page.locator(".brain-shell-content");
    const bar = page.getByTestId("page-tabs");
    await expect(page.getByTestId("permission-mode-panel")).toBeVisible();
    await page.mouse.move(width - 6, 500);
    await page.mouse.wheel(0, 2400);
    await expect.poll(() => body.evaluate((element) => element.scrollTop)).toBeGreaterThan(1500);
    const top = await body.evaluate((element) => element.getBoundingClientRect().top);
    expect(Math.abs((await bar.boundingBox()).y - top)).toBeLessThanOrEqual(1);

    await bar.getByRole("tablist").last().getByRole("tab").nth(2).click();
    const panel = page.locator("#theme-studio-title");
    await expect(panel).toBeInViewport();
    const tabs = await bar.boundingBox();
    expect(tabs.y).toBeGreaterThanOrEqual(top - 1);
    expect((await panel.boundingBox()).y).toBeGreaterThanOrEqual(tabs.y + tabs.height);
  });
}

for (const language of ["ko", "en"]) {
  for (const theme of ["light", "dark"]) {
    for (const [width, height] of WIDTHS) {
      test(`no label wraps and no control clips at ${width}px in ${language} ${theme}`, async ({ page }) => {
        test.setTimeout(180_000);
        await page.setViewportSize({ width, height });
        await page.addInitScript(([savedLanguage, savedTheme]) => {
          localStorage.setItem("lattice.productFlow.complete", "true");
          localStorage.setItem("lattice.language", savedLanguage);
          localStorage.setItem("lattice.theme", savedTheme);
          localStorage.setItem("lattice.mode", "advanced");
        }, [language, theme]);
        const found = [];
        await page.goto("/app");
        for (const route of ROUTES) {
          await page.goto(`/app#/${route}`);
          const ready = route.startsWith("admin/") ? ".admin-console" : "header.brain-topbar";
          await expect(page.locator(ready)).toBeVisible();
          await expect(page.locator(".brain-shell-loader")).toHaveCount(0);
          await page.waitForTimeout(250);
          await audit(page, route, found);
          if (route !== "settings") continue;
          const sections = page.getByTestId("page-tabs").getByRole("tablist").last().getByRole("tab");
          await expect(sections).toHaveCount(4);
          for (let index = 1; index < 4; index += 1) {
            await sections.nth(index).click();
            await page.waitForTimeout(150);
            await audit(page, `settings section ${index + 1}`, found);
          }
        }
        expect(found).toEqual([]);
      });
    }
  }
}
