import { afterEach, expect, it, vi } from "vitest";
import { webcrypto } from "node:crypto";
import { jsonResponse, recordFetch, resetDispatcher, sseResponse } from "@/test/apiClientHarness";
import { useAppStore } from "@/store/appStore";
import * as api from "./spatial";

afterEach(() => {
  resetDispatcher();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("retains workspace headers, idempotency and encoded path segments", async () => {
  useAppStore.setState({ workspaceId: "atlas" });
  const calls = recordFetch(() => jsonResponse({}));
  await api.getSpatialCapabilities();
  await api.approveBlenderBinary({ binary_sha256: "a" });
  const request = { format: "glb", snapshot_id: "s" } as const;
  await api.createSpatialExport(request, "retry");
  await api.createSpatialExport(request);
  await api.getSpatialExport("a/b");
  await api.approveSpatialExport("a/b", { approve: true, token: "t" });
  await api.deleteSpatialExport("a/b");
  await api.listSpatialBookmarks();
  await api.createSpatialBookmark({
    name: "Atlas", camera: { preset: "focus" }, focus_node_ids: [],
    filters: { search: "", group: "all", conflicts: false, importance: 0, superseded: false },
  });
  await api.updateSpatialBookmark("a/b", { name: "Atlas 2" });
  await api.deleteSpatialBookmark("a/b");
  expect(calls.map(c => c.method + " " + c.url.pathname.slice(12))).toEqual([
    "GET /capabilities", "POST /blender/approval", "POST /exports", "POST /exports",
    "GET /exports/a%2Fb", "POST /exports/a%2Fb/approval", "DELETE /exports/a%2Fb",
    "GET /bookmarks", "POST /bookmarks", "PATCH /bookmarks/a%2Fb", "DELETE /bookmarks/a%2Fb",
  ]);
  expect(calls.every(c => c.headers.get("x-workspace-id") === "atlas")).toBe(true);
  expect(calls[2]?.headers.get("x-lattice-idempotency-key")).toBe("retry");
  expect(calls[3]?.headers.has("x-lattice-idempotency-key")).toBe(false);
  recordFetch(() => new Response(null, { status: 204 }));
  expect((await api.deleteSpatialBookmark("a")).ok).toBe(true);
});

it("saves only matching bytes and releases the artifact URL", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("crypto", webcrypto);
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  const release = vi.fn();
  Object.assign(URL, { createObjectURL: () => "blob:artifact", revokeObjectURL: release });
  const job: api.SpatialJob = { job_id: "abc", format: "glb", progress: 100, status: "completed" };
  recordFetch(() => jsonResponse({}, 403));
  expect(await api.downloadVerified(job)).toBe(false);
  const calls = recordFetch(() => new Response("abc"));
  expect(await api.downloadVerified(job)).toBe(false);
  expect(click).not.toHaveBeenCalled();
  job.sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
  expect(await api.downloadVerified(job)).toBe(true);
  expect(calls[0]?.url.pathname).toBe("/api/spatial/exports/abc/download");
  expect(click).toHaveBeenCalledOnce();
  vi.advanceTimersByTime(1000);
  expect(release).toHaveBeenCalledWith("blob:artifact");
});

it("delivers only spatial export objects from the workspace event stream", async () => {
  useAppStore.setState({ workspaceId: "atlas" });
  const job = { job_id: "a/b", status: "running", progress: 50, format: "blend" };
  const calls = recordFetch(() => sseResponse([
    "event: spatial_export\ndata: broken\n\n",
    "event: heartbeat\ndata: {}\n\n",
    "event: spatial_export\ndata: null\n\n",
    `event: spatial_export\ndata: ${JSON.stringify(job)}\n\n`,
  ]));
  const onEvent = vi.fn();
  expect(await api.streamSpatialExportEvents("a/b", { onEvent })).toBe(true);
  expect(onEvent).toHaveBeenCalledExactlyOnceWith(job);
  expect(calls[0]?.url.pathname).toBe("/api/spatial/exports/a%2Fb/events");
  expect(calls[0]?.headers.get("accept")).toBe("text/event-stream");
  expect(calls[0]?.headers.get("x-workspace-id")).toBe("atlas");
  expect(await api.streamSpatialExportEvents("a/b", {})).toBe(true);
});

it("signals fallback for errors, missing bodies and non-stream responses", async () => {
  for (const response of [jsonResponse({}, 403), new Response(null), new Response(new Uint8Array()), jsonResponse({})]) {
    recordFetch(() => response);
    expect(await api.streamSpatialExportEvents("j", {})).toBe(false);
  }
});
