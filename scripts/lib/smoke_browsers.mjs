import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { createServer } from "node:net";
import path from "node:path";
import { chromium } from "playwright";

const wait = (time) => new Promise((done) => setTimeout(done, time));

export async function openChrome(extension, home) {
  const context = await chromium.launchPersistentContext(path.join(home, "profile"), {
    channel: process.env.LATTICE_BROWSER ? undefined : "chromium", executablePath: process.env.LATTICE_BROWSER, headless: true,
    args: [`--disable-extensions-except=${extension}`, `--load-extension=${extension}`],
  });
  const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
  const page = await context.newPage();
  return {
    version: context.browser()?.version() ?? "the browser",
    goto: (address) => page.goto(address),
    change: (script) => page.evaluate(script),
    remember: (values) => worker.evaluate((given) => chrome.storage.local.set(given), values),
    close: () => context.close(),
  };
}

async function freePort() {
  const server = createServer();
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address();
  await new Promise((done) => server.close(done));
  return port;
}

export async function openFirefox(extension) {
  const port = await freePort();
  const program = process.env.GECKOWEBDRIVER ? path.join(process.env.GECKOWEBDRIVER, "geckodriver") : "geckodriver";
  const driver = spawn(program, ["--port", String(port), "--allow-system-access"], { stdio: ["ignore", "ignore", "inherit"] });
  const failed = new Promise((_, reject) => driver.once("error", reject));
  failed.catch(() => {});
  let session = "";

  async function ask(method, to, body) {
    const response = await fetch(`http://127.0.0.1:${port}${session}${to}`, {
      method, headers: { "content-type": "application/json" }, body: body && JSON.stringify(body),
    });
    const { value } = await response.json();
    if (!response.ok) throw new Error(`Firefox: ${to}: ${value.message}`);
    return value;
  }

  async function ready() {
    for (let left = 100; left > 0; left -= 1) {
      const answer = await fetch(`http://127.0.0.1:${port}/status`).catch(() => null);
      if (answer?.ok) return;
      await wait(100);
    }
    throw new Error("geckodriver did not start");
  }

  try {
    await Promise.race([ready(), failed]);
    const id = randomUUID();
    const prefs = {
      "extensions.webextensions.uuids": JSON.stringify({ "browser@lattice.ai": id }),
      "extensions.originControls.grantByDefault": true,
    };
    const options = { args: ["-headless"], prefs };
    if (process.env.LATTICE_FIREFOX_BINARY) options.binary = process.env.LATTICE_FIREFOX_BINARY;
    const made = await ask("POST", "/session", { capabilities: { alwaysMatch: { browserName: "firefox", "moz:firefoxOptions": options } } });
    session = `/session/${made.sessionId}`;
    await ask("POST", "/moz/addon/install", { path: extension, temporary: true });
    const goto = (url) => ask("POST", "/url", { url });
    const run = (script, args = []) => ask("POST", "/execute/async", { script, args });
    return {
      version: `Firefox ${made.capabilities.browserVersion}`,
      goto,
      change: (script) => run(
        "const [text, done] = arguments; const tag = document.createElement('script'); tag.textContent = text; document.body.append(tag); done(null);",
        [`(${script})()`],
      ),
      async remember(values) {
        const before = await ask("GET", "/window");
        const open = await ask("GET", "/window/handles");
        await ask("POST", "/moz/context", { context: "chrome" });
        await ask("POST", "/execute/sync", {
          script: "gBrowser.addTab(arguments[0], { triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal() });",
          args: [`moz-extension://${id}/popup.html`],
        });
        await ask("POST", "/moz/context", { context: "content" });
        const handle = (await ask("GET", "/window/handles")).find((one) => !open.includes(one));
        await ask("POST", "/window", { handle });
        const opened = () => ask("POST", "/execute/sync", {
          script: "const page = window.wrappedJSObject ?? window; return Boolean(page.chrome?.storage?.local);",
          args: [],
        }).catch(() => false);
        for (let left = 100; !(await opened()) && left > 0; left -= 1) await wait(100);
        const problem = await run(
          "const [text, done] = arguments; const page = window.wrappedJSObject ?? window;"
            + "page.chrome.storage.local.set(page.JSON.parse(text)).then(() => done(null), (error) => done(String(error)));",
          [JSON.stringify(values)],
        );
        if (problem) throw new Error(problem);
        await ask("DELETE", "/window");
        await ask("POST", "/window", { handle: before });
      },
      async close() {
        await ask("DELETE", "").catch(() => {});
        driver.kill();
      },
    };
  } catch (error) {
    if (session) await ask("DELETE", "").catch(() => {});
    driver.kill();
    throw error;
  }
}
