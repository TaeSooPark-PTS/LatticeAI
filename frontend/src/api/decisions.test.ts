import { afterEach, describe, expect, it, vi } from "vitest";

import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { branchesApi, decisionsApi } from "./decisions";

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
    await decisionsApi.calibration("team");
    expect(calls.map((call) => `${call.method} ${call.url.pathname}`)).toEqual([
      "GET /api/brain/decisions",
      "GET /api/brain/decisions/dec%3A1%2F2",
      "POST /api/brain/decisions",
      "POST /api/brain/decisions/dec%3A1/outcomes",
      "GET /api/brain/calibration",
    ]);
    expect(calls[4]!.url.searchParams.get("scope")).toBe("team");
    expect(calls[3]!.body).toEqual({ happened: true });
  });

  it("asks the branch routes", async () => {
    const calls = recordFetch(() => jsonResponse({}));
    await branchesApi.list();
    await branchesApi.load("branch:1");
    await branchesApi.simulate({ branch: {} });
    await branchesApi.save({ title: "만약", branch: {} });
    expect(calls.map((call) => `${call.method} ${call.url.pathname}`)).toEqual([
      "GET /api/brain/whatif/branches",
      "GET /api/brain/whatif/branches/branch%3A1",
      "POST /api/brain/whatif/branches/simulate",
      "POST /api/brain/whatif/branches",
    ]);
  });
});
