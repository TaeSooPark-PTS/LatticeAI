const { test, expect } = require("@playwright/test");
const { collectViolations } = require("./layout_audit");

const labels = {
  en: {
    add: "Add step", apply: "Apply step", stepName: "Step name", save: "Save graph", live: "Live stream connected",
    start: "Start multi-agent run", synthesis: "Global synthesis",
  },
  ko: {
    add: "단계 추가", apply: "단계 적용", stepName: "단계 이름", save: "그래프 저장", live: "실시간 스트림 연결됨",
    start: "멀티 에이전트 실행", synthesis: "전역 합성",
  },
};
const viewports = {
  desktop: { width: 1440, height: 920 },
  mobile: { width: 390, height: 844 },
};

async function setUp(page, language, theme, viewport) {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  page.on("response", (response) => {
    if (response.status() >= 500) errors.push(`${response.status()} ${response.url()}`);
  });
  await page.setViewportSize(viewport);
  await page.addInitScript(({ language, theme }) => {
    localStorage.setItem("lattice.productFlow.complete", "true");
    localStorage.setItem("lattice.language", language);
    localStorage.setItem("lattice.theme", theme);
    localStorage.setItem("lattice.mode", "advanced");
    localStorage.setItem("lattice.graphViewMode", "3d");
    window.studioLongTasks = [];
    new PerformanceObserver((entries) => {
      for (const entry of entries.getEntries()) {
        window.studioLongTasks.push({ start: entry.startTime, duration: entry.duration });
      }
    }).observe({ type: "longtask" });
  }, { language, theme });
  return errors;
}

for (const [language, copy] of Object.entries(labels)) {
  for (const theme of ["light", "dark"]) {
    for (const [device, viewport] of Object.entries(viewports)) {
      test(`studio DAG, blackboard and communities · ${language} ${theme} ${device}`, async ({ page }) => {
        test.setTimeout(60_000);
        const errors = await setUp(page, language, theme, viewport);

        await page.goto("/app#/workflows");
        const workflowGraph = page.getByTestId("act-workflow-graph");
        await expect(workflowGraph.locator(".react-flow__node")).toHaveCount(4);
        await expect(page.getByText(copy.live, { exact: true })).toBeVisible();
        await page.getByRole("button", { name: copy.add, exact: true }).click();
        await expect(workflowGraph.locator(".react-flow__node")).toHaveCount(5);
        const step = page.getByRole("textbox", { name: copy.stepName });
        await expect(step).toHaveValue("step-5");
        await step.fill("Validate source");
        await page.getByRole("button", { name: copy.apply, exact: true }).click();
        const saveRequest = page.waitForRequest((request) =>
          request.method() === "PATCH" && request.url().endsWith("/workflows/api/definitions/wf-agent-review"),
        );
        await page.getByRole("button", { name: copy.save, exact: true }).click();
        const { nodes } = (await saveRequest).postDataJSON();
        expect(nodes).toEqual(expect.arrayContaining([expect.objectContaining({ id: "step-5", name: "Validate source" })]));
        expect(await page.evaluate(collectViolations)).toEqual([]);

        await page.goto("/app#/agents");
        const panel = page.getByTestId("multi-agent-panel");
        await panel.getByRole("textbox", { name: /multi-step goal|복합 목표/ }).fill("Compare local index strategies");
        await panel.getByRole("button", { name: "builder", exact: true }).click();
        await panel.getByRole("button", { name: copy.start, exact: true }).click();
        const blackboard = panel.getByTestId("multi-agent-blackboard");
        await expect(blackboard.getByText("Compared local index strategies.", { exact: false })).toBeVisible();
        await expect(blackboard.getByText(/builder:/)).toHaveCount(0);
        expect(await page.evaluate(collectViolations)).toEqual([]);

        await page.setExtraHTTPHeaders({ "x-visual-large-graph": "1" });
        await page.goto("/app#/knowledge-graph");
        const canvas = page.getByTestId("brain-graph-3d");
        await expect(canvas).toHaveAttribute("data-nodes", "500");
        await expect(canvas).toHaveAttribute("data-edges", "1500");
        const viewToggle = page.getByTestId("graph-view-toggle");
        await expect(viewToggle).toHaveAttribute("aria-pressed", "true");
        const originalCanvas = await canvas.locator("canvas").elementHandle();
        expect(originalCanvas).toBeTruthy();
        const measureFrom = await page.evaluate(async () => {
          await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          return performance.now();
        });
        await page.getByTestId("graph-communities-toggle").click();
        const communities = page.getByTestId("brain-communities-panel");
        await expect(communities.getByText("Retrieval Core", { exact: true })).toBeVisible();
        await communities.getByRole("textbox").fill("How do local indexes support retrieval?");
        await communities.getByRole("button", { name: copy.synthesis, exact: true }).click();
        await expect(communities.getByText("Local indexes ground retrieval in workspace evidence.")).toBeVisible();
        await page.locator(".graph-explorer-pick").first().click();
        await expect(page.getByTestId("graph-node-inspector")).toBeVisible();
        expect(await originalCanvas.evaluate((element) => element.isConnected)).toBe(true);
        await expect(canvas).toHaveAttribute("data-nodes", "500");
        await page.getByTestId("graph-inspector-close").click();
        const longTasks = await page.evaluate(async (start) => {
          await new Promise((resolve) => setTimeout(resolve, 250));
          const canvasEl = document.querySelector("[data-testid='brain-graph-3d'] canvas");
          const gl = canvasEl ? (canvasEl.getContext("webgl2") || canvasEl.getContext("webgl")) : null;
          const debugExt = gl ? gl.getExtension("WEBGL_debug_renderer_info") : null;
          const renderer = debugExt && gl ? String(gl.getParameter(debugExt.UNMASKED_RENDERER_WEBGL) || "") : "";
          const budgetMs = /swiftshader|llvmpipe|softpipe|mesa/i.test(renderer) ? 250 : 50;
          return window.studioLongTasks.filter((entry) => entry.start >= start && entry.duration > budgetMs);
        }, measureFrom);
        expect(longTasks).toEqual([]);
        await viewToggle.click();
        await expect(page.getByTestId("brain-cytoscape")).toBeVisible();
        await viewToggle.click();
        await expect(canvas).toBeVisible();
        expect(await page.evaluate(collectViolations)).toEqual([]);
        expect(errors).toEqual([]);
      });
    }
  }
}

test("studio gateway mocks replay a realtime event and correlate a metrics scrape", async ({ page, request }) => {
  const metrics = await request.get("/host/metrics", { headers: { "x-request-id": "studio-metrics" } });
  expect(metrics.ok()).toBe(true);
  expect(metrics.headers()["x-request-id"]).toBe("studio-metrics");
  expect(metrics.headers()["content-type"]).toContain("text/plain");
  expect(await metrics.text()).toContain("lattice_worker_running 0");

  await page.goto("/app");
  const event = await page.evaluate(() => new Promise((resolve, reject) => {
    const socket = new WebSocket(`ws://${location.host}/api/realtime/ws?last_event_id=rt:0`);
    socket.onmessage = ({ data }) => {
      resolve(JSON.parse(data));
      socket.close();
    };
    socket.onerror = () => reject(new Error("Realtime WebSocket failed to upgrade"));
  }));
  expect(event).toEqual({ id: "rt:1", seq: 1, type: "graph_updated", workspace_id: "personal" });
});
