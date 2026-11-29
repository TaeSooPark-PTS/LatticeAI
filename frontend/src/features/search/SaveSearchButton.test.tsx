import "@/i18n/brain";
import { fireEvent, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { collectionsApi } from "@/api/collections";
import { fail, ok, renderPage } from "@/test/renderPage";
import { SaveSearchButton } from "./SaveSearchButton";

it("saves the exact submitted search and typed filters after naming and pinning it", async () => {
  const filters = { since: "2026-05-01", until: "2026-06-01", include_historical: true, multi_hop: true };
  const save = vi.spyOn(collectionsApi, "create")
    .mockResolvedValueOnce({ ...fail("Limit reached", null), source: "live" })
    .mockResolvedValueOnce({ ...fail(undefined as unknown as string, null), source: "live" })
    .mockResolvedValue({ ...ok(null), source: "live" });
  renderPage(<SaveSearchButton language="en" query="  launch  " filters={filters} />);
  fireEvent.click(screen.getByRole("button", { name: "Save this search" }));
  const name = screen.getByRole("textbox", { name: "Collection name" });
  expect(name).toHaveValue("  launch  ");
  fireEvent.change(name, { target: { value: "" } });
  const submit = screen.getByRole("button", { name: "Save" });
  expect(submit).toBeDisabled();
  fireEvent.submit(submit.closest("form")!);
  expect(save).not.toHaveBeenCalled();
  fireEvent.change(name, { target: { value: "  May launch  " } });
  fireEvent.click(screen.getByRole("checkbox", { name: "Pin" }));
  fireEvent.click(submit);
  expect(await screen.findByRole("alert")).toHaveTextContent("Limit reached");
  fireEvent.click(submit);
  expect(await screen.findByRole("alert")).toHaveTextContent("Request could not be completed");
  fireEvent.click(submit);
  expect(await screen.findByText("Search saved.")).toBeVisible();
  expect(save).toHaveBeenLastCalledWith({ name: "May launch", query: "  launch  ", filters, pinned: true });
});
