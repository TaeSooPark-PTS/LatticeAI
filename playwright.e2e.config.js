const { defineConfig } = require("@playwright/test");

const baseURL = process.env.LTCAI_E2E_BASE_URL || "http://127.0.0.1:4899";
const token = process.env.LTCAI_E2E_TOKEN;

module.exports = defineConfig({
  testDir: "tests/e2e",
  timeout: 60_000,
  fullyParallel: false,
  workers: 1,
  reporter: [["list"], ["html", { outputFolder: "playwright-report/e2e", open: "never" }]],
  use: {
    baseURL,
    viewport: { width: 1440, height: 920 },
    screenshot: "only-on-failure",
    trace: "retain-on-failure",
    extraHTTPHeaders: token ? { "X-Lattice-Token": token } : {},
  },
});
