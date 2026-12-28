import { latticeApi } from "@/api/client";
import { isRecord } from "@/lib/utils";

export type RebaseOutcome = "rebased" | "already_applied";

const MAX_DIFF_LINES = 400;
const SMALL_TIER_DIFF_LINES = 40;
const LINEAR_MYERS_LIMIT = 4096;

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

async function sha256Hex(text: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new Error("Web Crypto is required to verify the current file.");
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest))
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

function lcsRowLengths(a: string[], aStart: number, aEnd: number, b: string[], bStart: number, bEnd: number, reverse: boolean): Int32Array {
  const n = aEnd - aStart;
  const m = bEnd - bStart;
  let prev = new Int32Array(m + 1);
  let curr = new Int32Array(m + 1);
  for (let i = 1; i <= n; i += 1) {
    const lineA = reverse ? a[aEnd - i]! : a[aStart + i - 1]!;
    curr[0] = 0;
    for (let j = 1; j <= m; j += 1) {
      const lineB = reverse ? b[bEnd - j]! : b[bStart + j - 1]!;
      curr[j] = lineA === lineB ? prev[j - 1]! + 1 : Math.max(prev[j]!, curr[j - 1]!);
    }
    const tmp = prev;
    prev = curr;
    curr = tmp;
  }
  return prev;
}

function hirschberg(
  a: string[],
  aStart: number,
  aEnd: number,
  b: string[],
  bStart: number,
  bEnd: number,
  out: string[],
): void {
  if (out.length >= MAX_DIFF_LINES) return;
  let i0 = aStart;
  let i1 = aEnd;
  let j0 = bStart;
  let j1 = bEnd;
  while (i0 < i1 && j0 < j1 && a[i0] === b[j0]) {
    i0 += 1;
    j0 += 1;
  }
  while (i0 < i1 && j0 < j1 && a[i1 - 1] === b[j1 - 1]) {
    i1 -= 1;
    j1 -= 1;
  }
  const n = i1 - i0;
  const m = j1 - j0;
  if (n === 0) {
    for (let j = j0; j < j1 && out.length < MAX_DIFF_LINES; j += 1) {
      out.push(`+${b[j]}`);
    }
    return;
  }
  if (m === 0) {
    for (let i = i0; i < i1 && out.length < MAX_DIFF_LINES; i += 1) {
      out.push(`-${a[i]}`);
    }
    return;
  }
  if (n === 1) {
    const line = a[i0]!;
    const matchIdx = b.slice(j0, j1).indexOf(line);
    if (matchIdx === -1) {
      out.push(`-${line}`);
      for (let j = j0; j < j1 && out.length < MAX_DIFF_LINES; j += 1) {
        out.push(`+${b[j]}`);
      }
      return;
    }
    for (let j = j0; j < j0 + matchIdx && out.length < MAX_DIFF_LINES; j += 1) {
      out.push(`+${b[j]}`);
    }
    for (let j = j0 + matchIdx + 1; j < j1 && out.length < MAX_DIFF_LINES; j += 1) {
      out.push(`+${b[j]}`);
    }
    return;
  }
  const mid = i0 + (n >> 1);
  const top = lcsRowLengths(a, i0, mid, b, j0, j1, false);
  const bot = lcsRowLengths(a, mid, i1, b, j0, j1, true);
  let bestScore = -1;
  let split = 0;
  for (let k = 0; k <= m; k += 1) {
    const score = top[k]! + bot[m - k]!;
    if (score > bestScore) {
      bestScore = score;
      split = k;
    }
  }
  hirschberg(a, i0, mid, b, j0, j0 + split, out);
  hirschberg(a, mid, i1, b, j0 + split, j1, out);
}

export function unifiedDiffLines(before: string, after: string, path: string): string[] {
  const header = [`--- a/${path}`, `+++ b/${path}`];
  const beforeLines = before.length ? before.split("\n") : [];
  const afterLines = after.length ? after.split("\n") : [];
  if (beforeLines.length > LINEAR_MYERS_LIMIT || afterLines.length > LINEAR_MYERS_LIMIT) {
    return [
      ...header,
      ...beforeLines.map((line) => `-${line}`),
      ...afterLines.map((line) => `+${line}`),
    ].slice(0, MAX_DIFF_LINES);
  }
  const body: string[] = [];
  hirschberg(beforeLines, 0, beforeLines.length, afterLines, 0, afterLines.length, body);
  if (!body.length) return [];
  return [...header, ...body].slice(0, MAX_DIFF_LINES);
}

export function canRebase(kind: string | undefined): boolean {
  return kind !== "hwpx_update" && kind !== "docx_update";
}

export async function rebaseProposal(itemId: string): Promise<RebaseOutcome> {
  const detail = await latticeApi.proposalDetail(itemId);
  if (!detail.ok) throw new Error(detail.error || `HTTP ${detail.status}`);
  const item = detail.data as Record<string, unknown>;
  const payload = isRecord(item.payload) ? item.payload : {};
  const path = typeof payload.path === "string" ? payload.path : "";
  const kind = typeof item.kind === "string" && item.kind ? item.kind : "file_update";
  if (!path) throw new Error("proposal payload has no path");
  if (!canRebase(kind)) throw new Error(`a ${kind} proposal cannot be rebased`);
  const staged = typeof payload.new_content === "string" ? payload.new_content : "";

  const current = await latticeApi.readWorkspaceFile(path);
  if (!current.ok && current.status !== 404) {
    throw new Error(current.error || `HTTP ${current.status}`);
  }
  const baseExists = current.ok;
  const currentContent = current.ok ? current.data.content : "";

  if (kind === "file_update" && baseExists && currentContent === staged) {
    await closeOriginal(itemId, "rebase: content already applied");
    return "already_applied";
  }
  if (kind === "file_delete" && !baseExists) {
    await closeOriginal(itemId, "rebase: file already deleted");
    return "already_applied";
  }

  const nextContent = kind === "file_delete" ? "" : staged;
  const diff = unifiedDiffLines(currentContent, nextContent, path);
  const baseSha = baseExists ? await sha256Hex(currentContent) : "";
  const created = await latticeApi.createReviewItem({
    title: typeof item.title === "string" && item.title ? item.title : path,
    summary: typeof item.summary === "string" ? item.summary : "",
    source: "change_proposal",
    kind,
    payload: {
      path,
      diff,
      ...(kind === "file_delete" ? {} : { new_content: staged }),
      tier: kind === "file_delete" ? "large" : diff.length <= SMALL_TIER_DIFF_LINES ? "small" : "large",
      before_bytes: utf8Bytes(currentContent),
      after_bytes: utf8Bytes(nextContent),
      base_exists: baseExists, base_sha256: baseSha,
    },
    provenance: {
      proposed_by: "user_rebase",
      reason: `rebased_from:${itemId}`,
      source_detail: "proposal_conflict_rebase",
    },
  });
  if (!created.ok) throw new Error(created.error || `HTTP ${created.status}`);
  const newId = String((created.data as Record<string, unknown>).id || "");
  await closeOriginal(itemId, newId ? `rebased_to:${newId}` : "rebased", newId);
  return "rebased";
}

export class PendingRejection extends Error {
  constructor(readonly original: string, readonly reason: string, readonly replacement: string, cause: unknown) {
    super([replacement, cause instanceof Error ? cause.message : String(cause)].filter(Boolean).join(" · "));
  }

  async retry(): Promise<RebaseOutcome> {
    await closeOriginal(this.original, this.reason, this.replacement);
    return this.reason.startsWith("rebased") ? "rebased" : "already_applied";
  }
}

async function closeOriginal(itemId: string, reason: string, replacement = "") {
  try {
    const result = await latticeApi.rejectProposal(itemId, reason);
    if (!result.ok) throw new Error(result.error || "HTTP " + result.status);
  } catch (error) {
    throw new PendingRejection(itemId, reason, replacement, error);
  }
}
