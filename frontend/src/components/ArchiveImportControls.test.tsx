import "@/i18n/brain";
import { act, fireEvent, screen } from "@testing-library/react";
import { useState } from "react";
import { expect, it } from "vitest";
import { latticeApi } from "@/api/client";
import { fail, ok, renderPage } from "@/test/renderPage";
import { ArchiveImportControls, useArchiveImport } from "./ArchiveImportControls";

function Harness() {
  const [path, setPath] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const operation = useArchiveImport();
  return <>
    <input aria-label="Path" value={path} onChange={(event) => setPath(event.target.value)} />
    <input aria-label="Passphrase" value={passphrase} onChange={(event) => setPassphrase(event.target.value)} />
    <ArchiveImportControls path={path} passphrase={passphrase} language="en" namespace="care" operation={operation} />
  </>;
}

const preview = () => screen.getByRole("button", { name: "Preview import" });
const apply = () => screen.getByRole("button", { name: "Import Brain" });
const confirmation = () => screen.getByRole("checkbox");
const mode = (value: string) => fireEvent.change(screen.getByRole("combobox"), { target: { value } });
const fill = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

it("defaults to merge and requires a fresh preview plus confirmation for replacement", async () => {
  renderPage(<Harness />, { api: { brainArchiveImport: ({ dry_run, mode }: { dry_run: boolean; mode: string }) => ok({ verified: true, dry_run, mode, preview: { merge: { conflicts: 2 } } }) } });
  expect(apply()).toBeDisabled();
  fill("Path", " /tmp/one.latticebrain ");
  expect(apply()).toBeDisabled();
  fill("Passphrase", "secret");
  fireEvent.click(preview());
  expect(await screen.findByText("Import preview ready · Conflicts 2")).toBeVisible();
  expect(latticeApi.brainArchiveImport).toHaveBeenLastCalledWith({ path: "/tmp/one.latticebrain", passphrase: "secret", mode: "merge", dry_run: true, confirm: false });

  mode("replace");
  expect(apply()).toBeDisabled();
  fireEvent.click(preview());
  fireEvent.click(await screen.findByRole("checkbox"));
  expect(apply()).toBeEnabled();
  fill("Path", "/tmp/two.latticebrain");
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(apply()).toBeDisabled();
  fireEvent.click(preview());
  fireEvent.click(await screen.findByRole("checkbox"));
  fill("Passphrase", "next");
  expect(apply()).toBeDisabled();
  fireEvent.click(preview());
  fireEvent.click(await screen.findByRole("checkbox"));
  mode("merge");
  mode("replace");
  expect(apply()).toBeDisabled();
  fireEvent.click(preview());
  fireEvent.click(await screen.findByRole("checkbox"));
  fireEvent.click(confirmation());
  expect(apply()).toBeDisabled();
  fireEvent.click(confirmation());
  fireEvent.click(apply());
  await screen.findByText(/Brain imported/);
  expect(latticeApi.brainArchiveImport).toHaveBeenLastCalledWith({ path: "/tmp/two.latticebrain", passphrase: "next", mode: "replace", dry_run: false, confirm: true });
  expect(apply()).toBeDisabled();
});

it("displays failed previews and failed transports without enabling replacement", async () => {
  renderPage(<Harness />, { api: { brainArchiveImport: fail("Wrong passphrase", null) } });
  fill("Path", "/tmp/brain.latticebrain");
  fill("Passphrase", "bad");
  mode("replace");
  fireEvent.click(preview());
  expect(await screen.findByRole("alert")).toHaveTextContent("Wrong passphrase");
  expect(apply()).toBeDisabled();
  const request = latticeApi.brainArchiveImport as unknown as { mockRejectedValueOnce: (reason: Error) => void };
  request.mockRejectedValueOnce(new Error("transport failed"));
  fireEvent.click(preview());
  expect(await screen.findByRole("alert")).not.toHaveTextContent("Wrong passphrase");
  expect(apply()).toBeDisabled();
});

it("drops the result of a preview when its inputs change mid-flight", async () => {
  let complete!: (value: unknown) => void;
  renderPage(<Harness />, { api: { brainArchiveImport: () => new Promise((resolve) => { complete = resolve; }) } });
  fill("Path", "/tmp/brain.latticebrain");
  fill("Passphrase", "secret");
  mode("replace");
  fireEvent.click(preview());
  expect(preview()).toBeDisabled();
  fill("Passphrase", "different");
  await act(async () => complete(ok({ preview: {} })));
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(preview()).toBeEnabled();
  expect(apply()).toBeDisabled();
});
