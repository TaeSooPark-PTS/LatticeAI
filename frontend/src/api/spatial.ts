import { holding } from "@/lib/held";
import { apiBase, apiJson, del, get, patch, post, workspaceHeaders } from "./base";
import { readEventStream } from "./eventStream";
import type { CameraPreset } from "@/features/brain3d/SpatialCamera";

export type SpatialGraph = {
  snapshot_id: string;
  truncated: boolean;
  ids: string[];
  labels: string[];
  types: string[];
  node_types: number[];
  updated_at: string[];
  communities: number[];
  importance: number[];
  superseded: number[];
  positions: number[];
  links: number[];
  community_hulls: unknown[];
};
const EMPTY_SPATIAL_GRAPH: SpatialGraph = {
  snapshot_id: "", truncated: false, ids: [], labels: [], types: [], node_types: [], updated_at: [],
  communities: [], importance: [], superseded: [], positions: [], links: [], community_hulls: [],
};
export const getSpatialGraph = (limit: number, signal?: AbortSignal) =>
  get("/knowledge-graph/spatial", EMPTY_SPATIAL_GRAPH, { limit }, signal);

const root = "/api/spatial";
const bookmarks = root + "/bookmarks";
const jobs = root + "/exports";
const jobPath = (id: string) => jobs + "/" + encodeURIComponent(id);

export type Blender = {
  state: string;
  approved: boolean;
  binary_sha256?: string | null;
  version?: string | null;
  available?: boolean;
  enabled: boolean;
  sandbox_enforced: boolean;
};
export type Capabilities = {
  blender: Blender;
  glb: boolean;
  limits: { max_nodes: number; max_edges: number; timeout_s: number; max_artifact_bytes: number };
};
export type ExportRequest = {
  snapshot_id: string;
  format: "glb" | "blend";
  scope?: unknown;
  limit?: number;
  include_superseded?: boolean;
};
export type SpatialJob = Pick<ExportRequest, "format"> & {
  job_id: string;
  status: string;
  progress: number;
  approval_token?: string;
  sha256?: string | null;
  bytes?: number | null;
  download_url?: string;
};
export type BookmarkInput = {
  name: string;
  snapshot_id?: string | null;
  scope?: unknown;
  layout_version?: number;
  camera: { preset: CameraPreset; angles?: number[]; center?: number[] };
  filters: { search: string; group: string; conflicts: boolean; importance: number; superseded: boolean };
  focus_node_ids: string[];
};
export type Bookmark = BookmarkInput & { id: string };

export const getSpatialCapabilities = () => get(root + "/capabilities", {} as Capabilities);
export const approveBlenderBinary = (body: { binary_sha256: string; enabled?: boolean }) =>
  post(root + "/blender/approval", body, {} as Blender);
export const createSpatialExport = (body: ExportRequest, idempotencyKey?: string) =>
  apiJson("POST", jobs, {
    body, shape: {} as SpatialJob,
    headers: idempotencyKey ? { "X-Lattice-Idempotency-Key": idempotencyKey } : undefined,
  });
export const getSpatialExport = (id: string) => get(jobPath(id), {} as SpatialJob);
export const approveSpatialExport = (id: string, body: { approve: boolean; token: string }) =>
  post(jobPath(id) + "/approval", body, {} as SpatialJob);
export const deleteSpatialExport = (id: string) => del(jobPath(id), {});
export const spatialExportDownloadUrl = (id: string) => jobPath(id) + "/download";
export const listSpatialBookmarks = () => get(bookmarks, { bookmarks: [] as Bookmark[] });
export const createSpatialBookmark = (body: BookmarkInput) => post(bookmarks, body, {} as Bookmark);
export const updateSpatialBookmark = (id: string, body: Partial<BookmarkInput>) =>
  patch(bookmarks + "/" + encodeURIComponent(id), body, {} as Bookmark);
export const deleteSpatialBookmark = (id: string) => del(bookmarks + "/" + encodeURIComponent(id), {});

export async function streamSpatialExportEvents(id: string, handlers: {
  onEvent?: (job: SpatialJob) => void;
  signal?: AbortSignal;
}) {
  const res = await fetch(await apiBase() + jobPath(id) + "/events", {
    credentials: "include",
    signal: handlers.signal,
    headers: { Accept: "text/event-stream", ...workspaceHeaders() },
  });
  if (!res.ok || !res.body || !(res.headers.get("content-type") || "").includes("text/event-stream")) return false;
  for await (const frame of readEventStream(res.body)) {
    if (!frame.malformed && frame.event === "spatial_export" && frame.data) {
      handlers.onEvent?.(frame.data as unknown as SpatialJob);
    }
  }
  return true;
}

export const downloadVerified = holding(async function downloadVerified(job: SpatialJob) {
  const response = await fetch(await apiBase() + spatialExportDownloadUrl(job.job_id), { credentials: "include", headers: workspaceHeaders() });
  if (!response.ok) return false;
  const bytes = await response.arrayBuffer();
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const hex = Array.from(digest, n => n.toString(16).padStart(2, "0")).join("");
  if (hex !== job.sha256) return false;
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([bytes]));
  link.download = "lattice-" + job.job_id + "." + job.format;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  return true;
});
