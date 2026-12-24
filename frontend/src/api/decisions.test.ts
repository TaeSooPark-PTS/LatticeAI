import { afterEach, describe, expect, it, vi } from "vitest";

import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { decisionsApi } from "./decisions";

afterEach(() => {
  vi.unstubAllGlobals();
  resetDispatcher();
});

describe("decisionsApi", () => {
  it("asks the decision routes and escapes ids", async () => {
    const calls = recordFetch(() => jsonResponse({}));
    await decisionsApi.list();
    await decisionsApi.load("dec:1/2");
    await decisionsApi.record({ title: "번역" } as never);
    await decisionsApi.report("dec:1", { happened: true });
    expect(calls.map((call) => `${call.method} ${call.url.pathname}`)).toEqual([
      "GET /api/brain/decisions",
      "GET /api/brain/decisions/dec%3A1%2F2",
      "POST /api/brain/decisions",
      "POST /api/brain/decisions/dec%3A1/outcomes",
    ]);
    expect(calls[3]!.body).toEqual({ happened: true });
  });
});
