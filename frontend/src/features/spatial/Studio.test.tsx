import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { PerspectiveCamera } from "three";
import { renderPage, ok } from "@/test/renderPage";
import { jsonResponse, recordFetch, resetDispatcher, setResponder } from "@/test/apiClientHarness";
import { useAppStore } from "@/store/appStore";
import { DigitalBrainExplorer } from "@/pages/brain/DigitalBrainExplorer";
import { SpatialSettingsPanel } from "../system/SpatialSettingsPanel";
import { CommandPalette } from "../command/CommandPalette";
import { ActiveModelIndicator } from "../brain/ActiveModelIndicator";
import { RetrievalPathPanel } from "../brain/RetrievalPathPanel";
import { MemoryStageHeader } from "../brain/MemoryStageHeader";
import { WorkflowSpatialPreview } from "../act/WorkflowSpatialPreview";
import { SpatialCamera } from "../brain3d/SpatialCamera";
import { MuseGlimmerShowcase } from "../library/MuseGlimmerShowcase";
import BlenderExportStudio from "./BlenderExportStudio";

vi.mock("@/pages/brain/CytoscapeGraph", () => ({ CytoscapeGraph: () => null }));

afterEach(() => {
  resetDispatcher();
  vi.restoreAllMocks();
  useAppStore.setState({ exportOpen: false, activeFiringTrace: null });
});

const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const blender = { enabled: true, approved: true, state: "ready", binary_sha256: "abc", sandbox_enforced: true };

it("discovers and pins the displayed binary, disables it and updates quality", async () => {
  let state = { ...blender, state: "disabled", enabled: false, approved: false };
  const calls = recordFetch(url => {
    if (url.pathname.endsWith("approval")) {
      state = state.enabled ? { ...state, enabled: false, state: "disabled" } : blender;
      return jsonResponse(state);
    }
    return jsonResponse({ blender: state });
  });
  renderPage(<SpatialSettingsPanel language="en" />);
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "dense" } });
  expect(localStorage.getItem("lattice.quality")).toBe("dense");
  await screen.findByText("Disabled");
  click("Trust this SHA-256 fingerprint and enable Blender");
  await screen.findByText("Ready");
  expect(calls[1]?.body).toEqual({ binary_sha256: "abc", enabled: true });
  click("Disable Blender");
  await screen.findByText("Disabled");
  state = { ...state, enabled: true, approved: false, state: "waiting_approval" };
  click("Refresh discovery");
  await screen.findByText("Binary approval required");
  state.sandbox_enforced = false;
  click("Refresh discovery");
  expect(await screen.findByText("Sandbox not enforced")).toBeTruthy();
  expect(screen.getByText(/Trust this/)).toBeDisabled();
});

it("requires both approvals, tracks queued work, reports verification failure and cancels", async () => {
  const job = { job_id: "j", format: "blend", status: "completed", progress: 100, sha256: "bad" };
  let checks = 0;
  const calls = recordFetch(url => {
    if (url.pathname.endsWith("capabilities")) return jsonResponse({ blender });
    if (url.pathname.endsWith("exports")) return jsonResponse({ ...job, status: "waiting_approval", approval_token: "secret" });
    if (url.pathname.endsWith("approval")) return jsonResponse({ ...job, status: "queued" });
    if (url.pathname.endsWith("download")) return jsonResponse({}, 404);
    if (url.pathname.endsWith("events")) return jsonResponse({}, 404);
    return jsonResponse(++checks === 1 ? { ...job, status: "running" } : job);
  });
  renderPage(<BlenderExportStudio language="en" snapshot="atlas" />);
  await screen.findByText("Ready");
  click("Blender 5.3.1 · .blend");
  await screen.findByText("Awaiting approval");
  click("Approve this export");
  await screen.findByText("Running");
  expect(calls[2]?.body).toEqual({ token: "secret", approve: true });
  await screen.findByText("Completed", {}, { timeout: 3000 });
  click("Verify SHA-256 and download");
  await screen.findByText("Operation failed");
  click("Cancel export");
  await waitFor(() => expect(screen.queryByText("Completed")).toBeNull());
  expect(calls.at(-1)?.method).toBe("DELETE");
});

it("exports native snapshots even when Blender is absent and reports host errors", async () => {
  const calls = recordFetch(url => url.pathname.endsWith("exports")
    ? jsonResponse({ detail: "stale snapshot" }, 409) : jsonResponse({}));
  const { client } = renderPage(<BlenderExportStudio language="en" snapshot="v2" />);
  const invalidate = vi.spyOn(client, "invalidateQueries");
  expect(screen.getByText("Blender 5.3.1 · .blend")).toBeDisabled();
  click("Native GLB");
  await screen.findByText("Graph changed; refreshed the latest snapshot. Try again.");
  expect(invalidate).toHaveBeenCalledWith({ queryKey: ["graph"] });
  expect(screen.queryByText("stale snapshot")).toBeNull();
  expect(calls.at(-1)?.body).toMatchObject({ snapshot_id: "v2", format: "glb", limit: 500 });
});

it("preserves rotated camera coordinates and focus", () => {
  const orbit = new SpatialCamera(new PerspectiveCamera(), true, 400);
  orbit.preset("community", { x: 1, y: 2, z: 3 });
  orbit.drag(17, 21);
  orbit.zoom(12);
  orbit.update(1, 0);
  const view = orbit.snapshot();
  orbit.preset("timeline");
  orbit.restore(view);
  expect(orbit.snapshot()).toEqual(view);
});

it("saves, reloads and deletes filtered views, exposes truncation and opens lazy export", async () => {
  const item = {
    id: "a", name: "Saved", camera: { preset: "timeline", angles: [0, 0, 4], center: [0, 0, 0] },
    filters: { search: "node", group: "all", importance: 0, conflicts: false, superseded: true },
    focus_node_ids: ["node"],
  };
  const calls = recordFetch(() => jsonResponse({ bookmarks: [item, { ...item, name: "Other", id: "b", focus_node_ids: [] }] }));
  useAppStore.setState({ graphViewMode: "3d" });
  renderPage(<DigitalBrainExplorer data={{ snapshot_id: "v3", truncated: true, nodes: [{ id: "node", title: "node" }] }} />, { language: "en" });
  await screen.findByText("Saved");
  expect(screen.getByText("Showing a subset of nodes")).toBeTruthy();
  click("Saved");
  expect(screen.getByDisplayValue("node")).toBeTruthy();
  click("Topology");
  const input = screen.getByLabelText("View name");
  fireEvent.change(input, { target: { value: "  mine  " } });
  click("Save view");
  await waitFor(() => expect(input).toHaveValue(""));
  expect(calls.find(c => c.method === "POST")?.body).toMatchObject({ name: "mine", camera: { preset: "topology" }, focus_node_ids: ["node"] });
  click("Update Saved to current view");
  await waitFor(() => expect(calls.find(c => c.method === "PATCH")?.body).toMatchObject({
    name: "Saved", camera: { preset: "topology" }, focus_node_ids: ["node"],
  }));
  await waitFor(() => expect(calls.at(-1)?.method).toBe("GET"));
  expect(calls.at(-2)?.url.pathname).toBe("/api/spatial/bookmarks/a");
  fireEvent.change(input, { target: { value: "  renamed " } });
  click("Update Saved to current view");
  await waitFor(() => expect(calls.filter(c => c.method === "PATCH")[1]?.body).toMatchObject({ name: "renamed" }));
  await waitFor(() => expect(screen.getByText("Save view")).toBeEnabled());
  click("Other");
  fireEvent.change(input, { target: { value: "second" } });
  click("Save view");
  await waitFor(() => expect(input).toHaveValue(""));
  click("Delete Saved");
  await waitFor(() => expect(calls.some(c => c.method === "DELETE")).toBe(true));
  click("Blender Export Studio");
  expect(await screen.findByText("Native GLB")).toBeTruthy();
});

it("uses spatial commands with no briefing and jumps from live traces and memory", async () => {
  useAppStore.setState({ activeFiringTrace: { nodeIds: [], edges: [{ source: "a", target: "b" }], timestamp: 1 } });
  renderPage(<><CommandPalette initialOpen language="en" /><RetrievalPathPanel language="en" /><MemoryStageHeader language="en" /></>);
  for (const name of ["Cycle 3D quality", "3D Knowledge Explorer", "Blender Export Studio", "Muse Glimmer 1.5 (30B)"]) {
    fireEvent.click(await screen.findByRole("option", { name }));
    if (name.startsWith("Blender")) expect(useAppStore.getState().exportOpen).toBe(true);
    fireEvent(window, new Event("lattice:open-command"));
  }
  expect(window.location.hash).toBe("#/models");
  expect(localStorage.getItem("lattice.quality")).toBe("dense");
  expect(screen.getByText("Retrieval edges · 1")).toBeTruthy();
  screen.getAllByRole("button", { name: "3D Knowledge Explorer" }).forEach(button => fireEvent.click(button));
  expect(window.location.hash).toBe("#/knowledge-graph");
});

it("distinguishes active and available speculative execution", () => {
  const indicator = (active: boolean) => <ActiveModelIndicator language="en" modelName="Muse"
    runtime={{ context_tokens: 32768, speculative: { active, plan: { kind: "dflash2" } } }} />;
  const view = render(indicator(true));
  expect(screen.getByText("DFlash-2 · Active")).toBeTruthy();
  view.rerender(indicator(false));
  expect(screen.getByText("DFlash-2 · Ready")).toBeTruthy();
});

it("prioritizes approval over running workflows", async () => {
  const { client } = renderPage(<WorkflowSpatialPreview language="en" />, { api: { workflowRuns: ok({ runs: [{ status: "running" }] }) } });
  await screen.findByText("Running");
  act(() => { client.setQueryData(["workflowRuns"], ok({ runs: [{ status: "waiting_approval" }] })); });
  await screen.findByText("Awaiting approval");
});

it("reports refused pinning, failed bookmark writes and cancellation without clearing the job", async () => {
  const refused = () => jsonResponse({ detail: "Access denied" }, 403);
  recordFetch(url => {
    if (url.pathname.endsWith("capabilities")) return jsonResponse({ blender });
    if (url.pathname.endsWith("bookmarks")) return refused();
    if (url.pathname.endsWith("exports")) return jsonResponse({ job_id: "x", status: "completed", sha256: "abc", progress: 100 });
    return refused();
  });
  const view = renderPage(<BlenderExportStudio language="en" snapshot="v2" />);
  await screen.findByText("Ready");
  click("Disable Blender");
  await screen.findByText("Access denied");
  click("Native GLB");
  await screen.findByText("Completed");
  click("Cancel export");
  await waitFor(() => expect(screen.getAllByText("Access denied")).toHaveLength(2));
  expect(screen.getByText("Completed")).toBeTruthy();
  view.unmount();
  useAppStore.setState({ graphViewMode: "3d" });
  renderPage(<DigitalBrainExplorer data={{ nodes: [{ id: "a" }] }} />, { language: "en" });
  fireEvent.change(screen.getByLabelText("View name"), { target: { value: "retry" } });
  click("Save view");
  await waitFor(() => expect(screen.getByText("Save view")).toBeEnabled());
  expect(screen.getByDisplayValue("retry")).toBeTruthy();
});

it("keeps the queued job visible after a polling failure", async () => {
  recordFetch(url => {
    if (url.pathname.endsWith("capabilities")) return jsonResponse({ blender });
    if (url.pathname.endsWith("exports")) return jsonResponse({ job_id: "p", status: "queued", progress: 0 });
    if (url.pathname.endsWith("events")) throw new Error("Disconnected");
    return jsonResponse({ detail: "Offline" }, 503);
  });
  renderPage(<BlenderExportStudio language="en" snapshot="v1" />);
  click("Native GLB");
  await screen.findByText("Offline");
  expect(screen.getByText("Queued")).toBeTruthy();
});

it("reacts to explicit ingestion activity and errors even when stage counts match", async () => {
  const { IngestionCrystal } = await import("../capture/IngestionCrystal");
  const status = (value: string) => ok({ stages: { received: { status: value } } });
  const { client } = renderPage(<IngestionCrystal language="en" />, { api: { pipelineStatus: status("working") } });
  await screen.findByText("Connecting sources");
  act(() => { client.setQueryData(["pipelineStatus"], status("error")); });
  await screen.findByText("Operation failed");
});

it("streams progress until completion without polling and aborts the subscription", async () => {
  const job = { job_id: "live", format: "glb", status: "queued", progress: 0 };
  const calls = recordFetch(url => url.pathname.endsWith("exports") ? jsonResponse(job) : jsonResponse({ blender }));
  renderPage(<BlenderExportStudio language="en" snapshot="atlas" />);
  await screen.findByText("Ready");
  let signal: AbortSignal | null | undefined;
  let stream: ReadableStreamDefaultController<Uint8Array>;
  setResponder((url, requestSignal) => {
    if (url.pathname.endsWith("exports")) return jsonResponse(job);
    signal = requestSignal;
    return new Response(new ReadableStream({ start(controller) { stream = controller; } }), {
      headers: { "content-type": "text/event-stream; charset=utf-8" },
    });
  });
  click("Native GLB");
  await screen.findByText("Queued");
  await waitFor(() => expect(signal?.aborted).toBe(false));
  const send = (status: string, progress: number) => stream.enqueue(new TextEncoder().encode(
    `event: spatial_export\ndata: ${JSON.stringify({ ...job, status, progress })}\n\n`,
  ));
  send("running", 55);
  await screen.findByText("Running");
  expect(screen.getByRole("progressbar")).toHaveValue(55);
  send("completed", 100);
  await screen.findByText("Completed");
  await waitFor(() => expect(signal?.aborted).toBe(true));
  stream!.close();
  expect(calls.slice(2).map(c => c.url.pathname)).toEqual(["/api/spatial/exports/live/events"]);
});

it("declines the pending export with its token and removes both decisions", async () => {
  const job = { job_id: "d", format: "blend", progress: 0 };
  const calls = recordFetch(url => {
    if (url.pathname.endsWith("capabilities")) return jsonResponse({ blender });
    if (url.pathname.endsWith("exports")) return jsonResponse({ ...job, status: "waiting_approval", approval_token: "secret" });
    return jsonResponse({ ...job, status: "cancelled" });
  });
  renderPage(<BlenderExportStudio language="en" snapshot="atlas" />);
  await screen.findByText("Ready");
  click("Blender 5.3.1 · .blend");
  await screen.findByText("Awaiting approval");
  click("Decline export");
  await screen.findByText("Cancelled");
  expect(calls.at(-1)?.url.pathname).toBe("/api/spatial/exports/d/approval");
  expect(calls.at(-1)?.body).toEqual({ token: "secret", approve: false });
  expect(screen.queryByText("Approve this export")).toBeNull();
  expect(screen.queryByText("Decline export")).toBeNull();
});

it("localizes absent multimodal support in both languages", async () => {
  recordFetch(() => jsonResponse({ multimodal: { status: "absent" } }));
  const view = render(<MuseGlimmerShowcase language="en" />);
  await screen.findByText("Multimodal · Absent");
  view.rerender(<MuseGlimmerShowcase language="ko" />);
  expect(screen.getByText("멀티모달 · 미포함")).toBeTruthy();
});
