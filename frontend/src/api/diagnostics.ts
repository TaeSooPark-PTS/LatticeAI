import { holding } from "@/lib/held";
import { apiBase, friendlyCaughtError, friendlyError, workspaceHeaders } from "./base";

export type DiagnosticsExportResult = {
  ok: boolean;
  lines: number;
  error?: string;
};

const FALLBACK_NAME = "lattice-diagnostics.json";

export const exportDiagnostics = holding(async function exportDiagnostics(): Promise<DiagnosticsExportResult> {
  const base = await apiBase();
  try {
    const res = await fetch(`${base}/host/diagnostics/export`, {
      method: "GET",
      credentials: "include",
      headers: { Accept: "application/json", ...workspaceHeaders() } satisfies HeadersInit,
    });
    if (!res.ok) {
      const payload = await res.json().catch(() => null);
      return { ok: false, lines: 0, error: friendlyError(payload, res.statusText || `HTTP ${res.status}`) };
    }
    const text = await res.text();
    const report = JSON.parse(text) as { log?: { lines?: unknown } };
    const lines = Array.isArray(report.log?.lines) ? report.log.lines.length : 0;
    const filename = /filename="([^"]+)"/.exec(res.headers.get("content-disposition") ?? "")?.[1];
    const url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = filename ?? FALLBACK_NAME;
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    URL.revokeObjectURL(url);
    return { ok: true, lines };
  } catch (err) {
    return { ok: false, lines: 0, error: friendlyCaughtError(err, "unreachable") };
  }
});
