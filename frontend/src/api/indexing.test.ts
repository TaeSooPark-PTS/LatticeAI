import { expect, it, vi } from "vitest";
import { get, post } from "./base";
import { indexingApi } from "./indexing";

vi.mock("./base", () => ({ get: vi.fn(), post: vi.fn() }));

it("lists indexing sources and addresses pause and resume by encoded ID", () => {
  indexingApi.sources();
  indexingApi.setWatching("source/a", false);
  indexingApi.setWatching("source/a", true);
  expect(get).toHaveBeenCalledWith("/workspace/indexing", { sources: [] });
  expect(post).toHaveBeenNthCalledWith(1, "/workspace/indexing/source%2Fa/pause", {}, {});
  expect(post).toHaveBeenNthCalledWith(2, "/workspace/indexing/source%2Fa/resume", {}, {});
});
