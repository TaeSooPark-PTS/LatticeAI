import { afterEach, describe, expect, it, vi } from "vitest";

import { latticeApi } from "./client";
import { failFetchWith, jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";

afterEach(() => {
  vi.restoreAllMocks();
  resetDispatcher();
});

function stubDownload() {
  URL.createObjectURL = vi.fn(() => "blob:lattice/diagnostics") as never;
  URL.revokeObjectURL = vi.fn() as never;
  const names: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    names.push(this.download);
  });
  return names;
}

const bundle = (body: unknown, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json", ...headers } });

describe("exportDiagnostics", () => {
  it("fetches the host bundle and saves it under the server's name", async () => {
    const names = stubDownload();
    const calls = recordFetch(() =>
      bundle(
        { schema_version: "lattice.host.diagnostics-export.v1", log: { lines: ["a", "b", "c"] } },
        { "content-disposition": 'attachment; filename="lattice-diagnostics-1765584000.json"' },
      ),
    );

    const res = await latticeApi.exportDiagnostics();

    expect(calls[0]!.method).toBe("GET");
    expect(calls[0]!.url.pathname).toBe("/host/diagnostics/export");
    expect(calls[0]!.headers.get("X-Lattice-Client")).toBe("web");
    expect(names).toEqual(["lattice-diagnostics-1765584000.json"]);
    expect(res).toEqual({ ok: true, lines: 3 });
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:lattice/diagnostics");
  });

  it("falls back to a default name and zero lines when the log is absent", async () => {
    const names = stubDownload();
    recordFetch(() => bundle({ schema_version: "lattice.host.diagnostics-export.v1" }));

    const res = await latticeApi.exportDiagnostics();

    expect(names).toEqual(["lattice-diagnostics.json"]);
    expect(res).toEqual({ ok: true, lines: 0 });
  });

  it("reports the host's refusal and downloads nothing", async () => {
    const names = stubDownload();
    recordFetch(() => jsonResponse({ detail: "Sign in to continue." }, 401));

    const res = await latticeApi.exportDiagnostics();

    expect(res).toMatchObject({ ok: false, lines: 0, error: "Sign in to continue." });
    expect(names).toEqual([]);
  });

  it("falls back to the status when the refusal has no readable body", async () => {
    stubDownload();
    recordFetch(() => new Response("<html>", { status: 502, statusText: "Bad Gateway" }));
    expect((await latticeApi.exportDiagnostics()).error).toBe("Bad Gateway");

    recordFetch(() => new Response("<html>", { status: 502 }));
    expect((await latticeApi.exportDiagnostics()).error).toBe("HTTP 502");
  });

  it("reports an unreachable host", async () => {
    failFetchWith(new TypeError("Failed to fetch"));

    const res = await latticeApi.exportDiagnostics();

    expect(res.ok).toBe(false);
    expect(res.error).toBeTruthy();
  });
});
