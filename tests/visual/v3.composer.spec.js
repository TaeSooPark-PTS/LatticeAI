const { test, expect } = require("@playwright/test");
const { trackPageErrors, bypassProductFlow } = require("./v3_helpers");

const WIDTHS = [1024, 1100, 1180, 1249, 1250, 1253, 1320, 1399, 1400, 1440, 1680, 1920, 2560];
const HEIGHTS = [720, 920];

const measure = () => {
  const box = (selector) => document.querySelector(selector).getBoundingClientRect();
  const composer = box(".brain-composer");
  const parts = Array.from(document.querySelector(".brain-composer-actions").children, (part) => part.getBoundingClientRect());
  const hint = document.querySelector(".brain-composer-hint");
  const text = document.createRange();
  text.selectNodeContents(hint);
  const overlaps = parts.some((one, index) => parts.slice(index + 1).some((other) =>
    one.left < other.right - 1 && other.left < one.right - 1 && one.top < other.bottom - 1 && other.top < one.bottom - 1));
  return {
    lines: new Set(Array.from(text.getClientRects(), (line) => Math.round(line.top))).size,
    outside: parts.some((part) => part.left < composer.left - 1 || part.right > composer.right + 1 || part.bottom > composer.bottom + 1),
    overlaps,
    sideways: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    height: Math.round(box(".brain-composer-actions").height),
  };
};

for (const language of ["ko", "en"]) {
  test(`the composer keeps its hint and buttons in shape at every window width (${language})`, async ({ page }) => {
    const errors = trackPageErrors(page);
    await bypassProductFlow(page);
    await page.addInitScript((value) => localStorage.setItem("lattice.language", value), language);

    const check = async (where) => {
      for (const height of HEIGHTS) {
        for (const width of WIDTHS) {
          await page.setViewportSize({ width, height });
          await expect(async () => {
            const shape = await page.evaluate(measure);
            const at = `${where} at ${width}x${height}: ${JSON.stringify(shape)}`;
            expect(shape.lines, at).toBeGreaterThan(0);
            expect(shape.lines, at).toBeLessThanOrEqual(2);
            expect(shape.height, at).toBeLessThanOrEqual(110);
            expect(shape.outside, at).toBe(false);
            expect(shape.overlaps, at).toBe(false);
            expect(shape.sideways, at).toBeLessThanOrEqual(1);
          }).toPass({ timeout: 2_000 });
          await expect(page.locator(".brain-composer-submit")).toBeInViewport({ ratio: 0.99 });
        }
      }
    };

    await page.setViewportSize({ width: 1440, height: 920 });
    await page.goto("/app");
    await expect(page.locator(".brain-composer")).toBeVisible();
    await check("home");

    await page.setViewportSize({ width: 1440, height: 920 });
    const rail = page.locator(".spatial-rail button[aria-expanded]");
    await rail.click();
    await expect(rail).toHaveAttribute("aria-expanded", "true");
    await check("home with the open rail");

    await page.setViewportSize({ width: 1440, height: 920 });
    await page.locator(".brain-composer textarea").fill("How does hybrid search rank results?");
    await page.locator(".brain-composer-submit").click();
    await expect(page.locator(".brain-chat-home-card.has-messages .brain-composer-hint")).toBeVisible();
    await check("conversation");
    expect(errors).toEqual([]);
  });
}
