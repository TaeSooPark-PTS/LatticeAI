import { afterEach, expect, it } from "vitest";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { checkModelFit, museId } from "./modelsFit";

afterEach(resetDispatcher);

it("posts the requested workload and returns the host plan without loading the model", async () => {
  const body = { model_id: museId, engine: "llamacpp", min_context_tokens: 8192, pressure_level: 1 };
  const calls = recordFetch(() => jsonResponse({ plan: { context_tokens: 32768 } }));
  expect((await checkModelFit(body)).data.plan.context_tokens).toBe(32768);
  expect(calls).toMatchObject([{ method: "POST", url: { pathname: "/models/fit" }, body }]);
});
