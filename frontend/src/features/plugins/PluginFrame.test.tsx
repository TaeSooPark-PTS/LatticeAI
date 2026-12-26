import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MarketplacePanel } from "@/features/library/ExtensionsPanels";
import { useAppStore } from "@/store/appStore";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { ok, renderPage } from "@/test/renderPage";
import * as pluginApi from "@/api/plugins";
import { CONNECT_TIMEOUT_MS, PluginFrame } from "./PluginFrame";
import { MAX_MESSAGES_PER_SECOND, MAX_PENDING_ACTIONS } from "./pluginBridge";
import { PLUGIN_CONNECT } from "./pluginProtocol";

const url = "http://127.0.0.1:4845/plugins/demo/index.html";
const slot = { id: "demo", name: "Demo", permissions: ["read_graph"], actions: ["greet"], ui: { url, gzip_bytes: 10 } };
const ports: MessagePort[] = [];

function plugin() {
  const frame = screen.getByTitle<HTMLIFrameElement>("Demo plugin screen");
  const post = vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation(() => undefined);
  fireEvent.load(frame);
  const [hello, target, transfer] = post.mock.calls[0] as unknown as [unknown, string, MessagePort[]];
  const port = transfer[0]!;
  ports.push(port);
  const inbox: Array<Record<string, unknown>> = [];
  port.onmessage = (event) => inbox.push(event.data);
  const ask = async (message: unknown) => {
    const seen = inbox.length;
    port.postMessage(message);
    await waitFor(() => expect(inbox.length).toBeGreaterThan(seen));
    return inbox[seen];
  };
  return { frame, hello, target, port, inbox, ask };
}

beforeEach(() => useAppStore.setState({ language: "en", theme: "dark" }));
afterEach(() => {
  ports.splice(0).forEach((port) => port.close());
  resetDispatcher();
  vi.useRealTimers();
  vi.restoreAllMocks();
  delete window.__TAURI__;
  delete window.__TAURI_INTERNALS__;
});

it("isolates the plugin and serves only typed requests, never the Tauri bridge", async () => {
  const invoke = vi.fn();
  window.__TAURI__ = { core: { invoke } };
  window.__TAURI_INTERNALS__ = { invoke };
  const run = vi.spyOn(pluginApi, "runPluginAction").mockResolvedValue(ok("hello") as never);
  render(<PluginFrame screen={slot} />);
  const demo = plugin();
  expect(demo.frame.getAttribute("sandbox")).toBe("allow-scripts");
  expect(demo.frame.hasAttribute("allow")).toBe(false);
  expect(demo.frame.getAttribute("referrerpolicy")).toBe("no-referrer");
  expect(demo.hello).toEqual({ type: PLUGIN_CONNECT, version: 1 });
  expect(demo.target).toBe("*");
  expect(screen.getByRole("status").textContent).toBe("Connecting to the plugin.");

  expect(await demo.ask({ cmd: "backend_status" })).toEqual({ id: null, ok: false, error: "invalid_message" });
  for (const method of ["invoke", "plugin:dialog|open", "restart_backend", "__proto__"]) {
    expect(await demo.ask({ id: "t", method, params: { cmd: "restart_backend" } })).toMatchObject({ error: "unknown_method" });
  }
  expect(screen.getByRole("status").textContent).toBe("Connecting to the plugin.");

  expect(await demo.ask({ id: "a", method: "context.get" })).toEqual({
    id: "a",
    ok: true,
    result: { version: 1, pluginId: "demo", permissions: ["read_graph"], language: "en", theme: "dark" },
  });
  await screen.findByText("The plugin is connected.");
  await act(async () => { await demo.ask({ id: "b", method: "ui.resize", params: { height: 500 } }); });
  expect(demo.frame.style.height).toBe("500px");
  await act(async () => {
    await demo.ask({ id: "c", method: "ui.notify", params: { level: "error", message: "<b>bad</b>" } });
  });
  expect(screen.getByRole("status").textContent).toBe("Demo: <b>bad</b>");
  expect(await demo.ask({ id: "d", method: "action.run", params: { action: "greet", input: { to: "you" } } }))
    .toEqual({ id: "d", ok: true, result: "hello" });
  expect(run).toHaveBeenCalledWith({ plugin_id: "demo", action: "greet", input: { to: "you" } });

  act(() => useAppStore.setState({ theme: "light" }));
  await waitFor(() => expect(demo.inbox.at(-1)).toMatchObject({ event: "context", data: { theme: "light" } }));
  expect(invoke).not.toHaveBeenCalled();
});

it("reports failed actions and limits work in flight", async () => {
  const release: Array<() => void> = [];
  const run = vi.spyOn(pluginApi, "runPluginAction")
    .mockResolvedValueOnce({ ...ok(null), ok: false } as never)
    .mockRejectedValueOnce(new Error("offline"))
    .mockImplementation(() => new Promise((resolve) => { release.push(() => resolve(ok(1) as never)); }));
  render(<PluginFrame screen={slot} />);
  const demo = plugin();
  const greet = (id: string) => ({ id, method: "action.run", params: { action: "greet" } });
  expect(await demo.ask(greet("x"))).toEqual({ id: "x", ok: false, error: "action_failed" });
  expect(await demo.ask(greet("y"))).toEqual({ id: "y", ok: false, error: "action_failed" });
  for (let i = 0; i < MAX_PENDING_ACTIONS; i += 1) demo.port.postMessage(greet(`p${i}`));
  expect(await demo.ask(greet("z"))).toEqual({ id: "z", ok: false, error: "too_many_requests" });
  expect(run).toHaveBeenCalledTimes(2 + MAX_PENDING_ACTIONS);
  release.forEach((done) => done());
  await waitFor(() => expect(demo.inbox.filter((item) => item.ok)).toHaveLength(MAX_PENDING_ACTIONS));
});

it("stops answering a plugin that floods the bridge, then recovers", async () => {
  const clock = vi.spyOn(performance, "now").mockReturnValue(5000);
  render(<PluginFrame screen={slot} />);
  const demo = plugin();
  for (let i = 0; i < MAX_MESSAGES_PER_SECOND + 20; i += 1) demo.port.postMessage({ id: "f", method: "context.get" });
  await waitFor(() => expect(demo.inbox.at(-1)).toEqual({ id: null, ok: false, error: "too_many_requests" }));
  expect(demo.inbox).toHaveLength(MAX_MESSAGES_PER_SECOND + 1);
  clock.mockReturnValue(6000);
  expect(await demo.ask({ id: "g", method: "context.get" })).toMatchObject({ id: "g", ok: true });
});

it("disconnects a plugin that navigates away and can open it again", async () => {
  render(<PluginFrame screen={slot} />);
  const demo = plugin();
  await act(async () => { await demo.ask({ id: "a", method: "ui.notify", params: { level: "info", message: "early" } }); });
  expect(screen.getByRole("status").textContent).toBe("Demo: early");
  demo.port.postMessage({ id: "late", method: "ui.notify", params: { level: "info", message: "late" } });
  fireEvent.load(demo.frame);
  expect(screen.getByRole("status").textContent).toMatch("moved to another page");
  expect(screen.queryByTitle("Demo plugin screen")).toBeNull();
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(screen.getByRole("status").textContent).toMatch("moved to another page");
  fireEvent.click(screen.getByRole("button", { name: "Open the plugin again" }));
  expect(await plugin().ask({ id: "b", method: "context.get" })).toMatchObject({ ok: true });
});

it("drops the answer to an action that ends after the plugin is gone", async () => {
  const calls = recordFetch(() => jsonResponse({ done: true }));
  const { unmount } = render(<PluginFrame screen={slot} />);
  const demo = plugin();
  expect(await demo.ask({ id: "a", method: "action.run", params: { action: "greet" } }))
    .toEqual({ id: "a", ok: true, result: { done: true } });
  expect(calls[0]).toMatchObject({ method: "POST", body: { plugin_id: "demo", action: "greet", input: {} } });
  expect(calls[0]!.url.pathname).toBe("/plugins/execute");
  let finish = () => {};
  vi.spyOn(pluginApi, "runPluginAction").mockImplementation(() => new Promise((resolve) => {
    finish = () => resolve(ok(1) as never);
  }));
  demo.port.postMessage({ id: "b", method: "action.run", params: { action: "greet" } });
  await waitFor(() => expect(pluginApi.runPluginAction).toHaveBeenCalled());
  unmount();
  finish();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(demo.inbox).toHaveLength(1);
});

it("closes a plugin that never answers", () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  render(<PluginFrame screen={slot} />);
  plugin();
  act(() => { vi.advanceTimersByTime(CONNECT_TIMEOUT_MS); });
  expect(screen.getByRole("status").textContent).toMatch("did not answer");
  fireEvent.click(screen.getByRole("button", { name: "Open the plugin again" }));
  act(() => { vi.advanceTimersByTime(CONNECT_TIMEOUT_MS); });
  expect(screen.getByRole("status").textContent).toMatch("did not answer");
});

it("lists screens of installed plugins only when a plugin has one", async () => {
  const demo = { id: "demo", name: "Demo", installed: true, enabled: true, ui: { url, gzip_bytes: 10 } };
  renderPage(<MarketplacePanel />, {
    language: "en",
    api: { pluginsRegistry: ok({ plugins: [demo, { ...demo, id: "far", name: "Far", ui: { url: "https://x.example/" } }, { id: "plain" }] }) },
  });
  const open = await screen.findByRole("button", { name: "Open Demo" });
  expect(screen.getByText("Far: the screen address is not in the separate plugin area.")).toBeTruthy();
  fireEvent.click(open);
  expect(screen.getByTitle("Demo plugin screen").getAttribute("src")).toBe(url);
  fireEvent.click(open);
  expect(screen.queryByTitle("Demo plugin screen")).toBeNull();
});
