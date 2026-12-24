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
};

export type CanvasBoardRecord = {
  board_id: string;
  name: string;
  version: number;
  updated_at: string;
  content: string;
};

export type CanvasBoardWrite = { name: string; base_version: number; content: string };
