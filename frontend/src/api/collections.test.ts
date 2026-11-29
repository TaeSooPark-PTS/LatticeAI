import { afterEach, expect, it } from "vitest";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { collectionHref, collectionsApi } from "./collections";

afterEach(resetDispatcher);

it("uses typed request bodies and encodes collection IDs for each endpoint", async () => {
  const calls = recordFetch(() => jsonResponse({}));
  const id = "a/b";
  const input = { name: "Mine", query: "release", filters: { include_historical: true } };
  await collectionsApi.list();
  await collectionsApi.create(input);
  await collectionsApi.update(id, { pinned: true });
  await collectionsApi.run(id);
  await collectionsApi.seen(id, { revision: 2, run_id: "receipt" });
  await collectionsApi.remove(id);
  expect(calls.map(({ method, url, body }) => [method, url.pathname, body])).toEqual([
    ["GET", "/api/collections", undefined],
    ["POST", "/api/collections", input],
    ["PATCH", "/api/collections/a%2Fb", { pinned: true }],
    ["POST", "/api/collections/a%2Fb/run", {}],
    ["POST", "/api/collections/a%2Fb/seen", { revision: 2, run_id: "receipt" }],
    ["DELETE", "/api/collections/a%2Fb", undefined],
  ]);
  expect(collectionHref(id)).toBe("/hybrid-search?collection=a%2Fb");
});
