import "@/i18n/brain";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { collectionsApi, type SavedCollection } from "@/api/collections";
import { fail, ok, renderPage } from "@/test/renderPage";
import { SavedCollections } from "./SavedCollections";

function saved(id: string, pinned: boolean): SavedCollection {
  return { id, name: id, query: "launch", filters: {}, pinned, revision: 2, last_seen_at: null, created_at: 1, updated_at: 2 };
}

const result = {
  matches: [{ id: "result-node", title: "Launch fact", type: "Document", summary: "A result", is_new: true }],
  revision: 2,
  run_id: "receipt",
  new_count: 1,
};

it("shows only pinned collections on Brain Home and encodes their links", async () => {
  vi.spyOn(collectionsApi, "list").mockResolvedValue({ ...ok({ collections: [saved("Pin/a", true), saved("Other", false)] }), source: "live" });
  renderPage(<SavedCollections language="en" pinnedOnly />);
  expect(await screen.findByRole("link", { name: "Pin/a" })).toHaveAttribute("href", "#/hybrid-search?collection=Pin%2Fa");
  expect(screen.queryByRole("link", { name: "Other" })).toBeNull();
});

it("opens a linked run, shows matches and acknowledges the actual revision", async () => {
  vi.spyOn(collectionsApi, "list").mockResolvedValue({ ...ok({ collections: [saved("Launch", true)] }), source: "live" });
  const run = vi.spyOn(collectionsApi, "run").mockResolvedValue({ ...ok(result), source: "live" });
  const seen = vi.spyOn(collectionsApi, "seen")
    .mockResolvedValueOnce({ ...fail("", { seen: false }), source: "live" })
    .mockResolvedValue({ ...ok({ seen: true }), source: "live" });
  renderPage(<SavedCollections language="en" focusId="Launch" />);
  expect(await screen.findByText("1 new results")).toBeVisible();
  expect(await screen.findByText("Launch fact")).toBeVisible();
  expect(run).toHaveBeenCalledWith("Launch");
  fireEvent.click(screen.getByRole("button", { name: "Mark as seen" }));
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Request could not be completed"));
  fireEvent.click(screen.getByRole("button", { name: "Mark as seen" }));
  expect(await screen.findByRole("button", { name: "Marked as seen" })).toBeDisabled();
  expect(seen).toHaveBeenLastCalledWith("Launch", { run_id: "receipt", revision: 2 });
});

it("pins, runs and removes a collection using its own ID", async () => {
  const collection = saved("Launch", false);
  const list = vi.spyOn(collectionsApi, "list").mockResolvedValue({ ...ok({ collections: [collection] }), source: "live" });
  vi.spyOn(collectionsApi, "run").mockResolvedValue({ ...ok(result), source: "live" });
  const update = vi.spyOn(collectionsApi, "update").mockImplementation(async () => {
    collection.pinned = true;
    return { ...ok(collection), source: "live" };
  });
  const remove = vi.spyOn(collectionsApi, "remove")
    .mockResolvedValueOnce({ ...fail(undefined as unknown as string, { deleted: false }), source: "live" })
    .mockImplementation(async () => {
      list.mockResolvedValue({ ...ok({ collections: [] }), source: "live" });
      return { ...ok({ deleted: true }), source: "live" };
    });
  renderPage(<SavedCollections language="en" />);
  fireEvent.click(await screen.findByRole("button", { name: "Pin" }));
  await screen.findByRole("button", { name: "Unpin" });
  expect(update).toHaveBeenCalledWith("Launch", { pinned: true });
  fireEvent.click(screen.getByRole("button", { name: "Launch" }));
  await screen.findByText("1 new results");
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("button", { name: "Confirm delete" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Request could not be completed"));
  fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));
  expect(await screen.findByText("Save a search from its results.")).toBeVisible();
  expect(remove).toHaveBeenLastCalledWith("Launch");
  await waitFor(() => expect(screen.queryByText("1 new results")).toBeNull());
});

it("displays listing and run errors when the saved query becomes unavailable", async () => {
  const list = vi.spyOn(collectionsApi, "list").mockResolvedValue({ ...fail("", { collections: [] }), source: "live" });
  const first = renderPage(<SavedCollections language="en" />);
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Request could not be completed"));
  first.unmount();
  list.mockResolvedValue({ ...ok({ collections: [saved("Launch", false)] }), source: "live" });
  vi.spyOn(collectionsApi, "run").mockResolvedValue({ ...fail("", null), source: "live" });
  renderPage(<SavedCollections language="en" />);
  fireEvent.click(await screen.findByRole("button", { name: "Launch" }));
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Request could not be completed"));
  vi.spyOn(collectionsApi, "remove").mockResolvedValueOnce({ ...ok({ deleted: true }), source: "live" });
  const third = renderPage(<SavedCollections language="en" />);
  const deletes = await screen.findAllByRole("button", { name: "Delete" });
  fireEvent.click(deletes[deletes.length - 1]!);
  fireEvent.click(screen.getByRole("button", { name: "Confirm delete" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Confirm delete" })).toBeNull());
  third.unmount();
});
