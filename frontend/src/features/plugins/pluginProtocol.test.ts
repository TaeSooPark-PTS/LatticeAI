import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  isPluginUrl,
  parsePluginRequest,
  PLUGIN_MAX_HEIGHT,
  PLUGIN_MESSAGE_MAX_CHARS,
  PLUGIN_MIN_HEIGHT,
  PLUGIN_ORIGIN_PORTS,
  PLUGIN_UI_MAX_GZIP_BYTES,
  readPluginScreen,
} from "./pluginProtocol";

const HOST = "http://127.0.0.1:4825";
const url = "http://127.0.0.1:4845/plugins/demo/index.html";
const plugin = {
  id: "demo",
  name: " Demo ",
  installed: true,
  enabled: true,
  permissions: ["read_graph", 3],
  provides: { actions: ["greet"] },
  ui: { url, gzip_bytes: 10 },
};

describe("plugin origin", () => {
  it("accepts only a page of the same plugin on the reserved loopback ports", () => {
    expect(isPluginUrl(url, "demo", HOST)).toBe(true);
    for (const bad of [
      7,
      "nope",
      "https://127.0.0.1:4845/plugins/demo/",
      "http://localhost:4845/plugins/demo/",
      "http://evil.example:4845/plugins/demo/",
      "http://127.0.0.1:4825/plugins/demo/",
      "http://127.0.0.1:4855/plugins/demo/",
      "http://u@127.0.0.1:4845/plugins/demo/",
      "http://:p@127.0.0.1:4845/plugins/demo/",
      "http://127.0.0.1:4845/plugins/other/",
      "http://127.0.0.1:4845/plugins/demo/../other/",
      "javascript:alert(1)",
    ]) expect(isPluginUrl(bad, "demo", HOST)).toBe(false);
    expect(isPluginUrl(url, "demo", "http://127.0.0.1:4845")).toBe(false);
  });

  it("opens exactly those ports in the desktop policy and keeps them out of the Tauri capability", () => {
    const { security } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")).app;
    const ports = Array.from(
      { length: PLUGIN_ORIGIN_PORTS.last - PLUGIN_ORIGIN_PORTS.first + 1 },
      (_, index) => `http://127.0.0.1:${PLUGIN_ORIGIN_PORTS.first + index}`,
    );
    for (const policy of [security.csp, security.devCsp]) {
      expect(/frame-src ([^;]+)/.exec(policy)?.[1]?.split(" ")).toEqual(ports);
      expect(/script-src ([^;]+)/.exec(policy)?.[1]).not.toContain(":4845");
    }
    const capability = JSON.parse(readFileSync("src-tauri/capabilities/default.json", "utf8"));
    expect(capability).not.toHaveProperty("remote");
    expect(capability.windows).toEqual(["main"]);
    expect(capability.permissions).toEqual([
      "core:event:default",
      "core:webview:allow-internal-toggle-devtools",
      "core:window:allow-internal-toggle-maximize",
    ]);
  });
});

describe("plugin screen", () => {
  it("reads a usable screen and ignores plugins without one", () => {
    expect(readPluginScreen(plugin, HOST)).toEqual({
      ok: true,
      screen: { id: "demo", name: "Demo", permissions: ["read_graph"], actions: ["greet"], ui: { url, gzip_bytes: 10 } },
    });
    expect(readPluginScreen({ ...plugin, permissions: null, provides: null }, HOST)).toMatchObject({
      screen: { permissions: [], actions: [] },
    });
    expect(readPluginScreen({ id: "demo" }, HOST)).toBeNull();
    expect(readPluginScreen(null, HOST)).toBeNull();
  });

  it.each([
    [{ id: "../x" }, "id"],
    [{ id: 4 }, "id"],
    [{ installed: false }, "disabled"],
    [{ enabled: undefined }, "disabled"],
    [{ ui: { url: HOST, gzip_bytes: 1 } }, "url"],
    [{ ui: { url } }, "size"],
    [{ ui: { url, gzip_bytes: 0 } }, "size"],
    [{ ui: { url, gzip_bytes: PLUGIN_UI_MAX_GZIP_BYTES + 1 } }, "size"],
  ])("refuses %j", (change, problem) => {
    expect(readPluginScreen({ ...plugin, ...change }, HOST)).toMatchObject({ ok: false, problem });
  });

  it("falls back to the ID as the name", () => {
    expect(readPluginScreen({ ...plugin, name: "", enabled: false }, HOST)).toMatchObject({ name: "demo" });
  });
});

describe("plugin request", () => {
  const parse = (message: unknown) => parsePluginRequest(message, ["greet"]);

  it("accepts the typed methods", () => {
    expect(parse({ id: "1", method: "context.get" })).toEqual({ ok: true, request: { id: "1", method: "context.get" } });
    expect(parse({ id: "1", method: "ui.resize", params: { height: 1 } })).toMatchObject({ request: { height: PLUGIN_MIN_HEIGHT } });
    expect(parse({ id: "1", method: "ui.resize", params: { height: 9e9 } })).toMatchObject({ request: { height: PLUGIN_MAX_HEIGHT } });
    expect(parse({ id: "1", method: "ui.notify", params: { level: "info", message: " hi " } }))
      .toMatchObject({ request: { notice: { level: "info", message: "hi" } } });
    expect(parse({ id: "1", method: "action.run", params: { action: "greet" } })).toMatchObject({ request: { input: {} } });
    expect(parse({ id: "1", method: "action.run", params: { action: "greet", input: { a: 1 } } }))
      .toMatchObject({ request: { action: "greet", input: { a: 1 } } });
  });

  it.each([
    [undefined, "invalid_message"],
    ["text", "invalid_message"],
    [{ method: "context.get" }, "invalid_message"],
    [{ id: "a b", method: "context.get" }, "invalid_message"],
    [{ id: "1", method: "action.run", params: { input: "x".repeat(PLUGIN_MESSAGE_MAX_CHARS) } }, "invalid_message"],
    [{ id: "1", method: "context.get", params: [] }, "invalid_params"],
    [{ id: "1", method: "ui.resize", params: { height: "9" } }, "invalid_params"],
    [{ id: "1", method: "ui.resize", params: { height: NaN } }, "invalid_params"],
    [{ id: "1", method: "ui.notify", params: { level: "fatal", message: "x" } }, "invalid_params"],
    [{ id: "1", method: "ui.notify", params: { level: "info" } }, "invalid_params"],
    [{ id: "1", method: "ui.notify", params: { level: "info", message: "x".repeat(281) } }, "invalid_params"],
    [{ id: "1", method: "action.run" }, "invalid_params"],
    [{ id: "1", method: "action.run", params: { action: "greet", input: 1 } }, "invalid_params"],
    [{ id: "1", method: "action.run", params: { action: "wipe" } }, "action_not_declared"],
    [{ id: "1", method: "tauri.invoke" }, "unknown_method"],
    [{ id: "1", method: "constructor" }, "unknown_method"],
  ])("refuses %j", (message, error) => {
    expect(parse(message)).toMatchObject({ ok: false, error });
  });

  it("refuses a message that cannot be plain JSON", () => {
    const loop: Record<string, unknown> = { id: "1", method: "context.get" };
    loop.self = loop;
    expect(parse(loop)).toEqual({ ok: false, id: null, error: "invalid_message" });
  });
});
