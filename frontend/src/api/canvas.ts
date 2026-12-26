import { get, post, put, type ApiResult } from "./base";

export type SegmentRef = { document_id: string; revision: string; segment_id: string };

export type SegmentView = {
  ref: SegmentRef;
  state: "current" | "superseded" | "missing";
  title: string;
  excerpt: string;
};

export type MediaView = { asset_id: string; media_type: string; thumbnail_url: string | null };

export type CanvasSources = {
  segments?: (refs: SegmentRef[]) => Promise<SegmentView[]>;
  media?: (assetIds: string[]) => Promise<MediaView[]>;
  passages?: (documentId: string) => Promise<SegmentView[]>;
};

export type CanvasBoards = {
  load: () => Promise<CanvasBoardRecord | null>;
  save: (write: CanvasBoardWrite) => Promise<{ version: number } | "conflict">;
};

export type CanvasBoardRecord = {
  board_id: string;
  name: string;
  version: number;
  updated_at: string;
  content: string;
};

export type CanvasBoardWrite = { name: string; base_version: number; content: string };

const BOARD_PATH = "/canvas/boards/main";
const TRANSFER_MS = 60_000;

async function answered<T>(request: Promise<ApiResult<T>>): Promise<T> {
  const result = await request;
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

export const canvasSources: Required<CanvasSources> = {
  segments: async (refs) => (await answered(post("/canvas/segments", { refs }, { segments: [] as SegmentView[] }))).segments,
  media: async (assetIds) => (await answered(post("/canvas/media", { asset_ids: assetIds }, { media: [] as MediaView[] }))).media,
  passages: async (documentId) => (
    await answered(get("/canvas/segments", { segments: [] as SegmentView[] }, { document_id: documentId }))
  ).segments,
};

export const canvasBoards: CanvasBoards = {
  load: async () => {
    const request = get(BOARD_PATH, {} as CanvasBoardRecord);
    return (await request).status === 404 ? null : answered(request);
  },
  save: async (write) => {
    const request = put(BOARD_PATH, write, {} as CanvasBoardRecord, TRANSFER_MS);
    return (await request).status === 409 ? "conflict" : answered(request);
  },
};
