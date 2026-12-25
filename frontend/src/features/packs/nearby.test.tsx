import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as api from "@/api/packs";
import type { NearbyBox, NearbyPage, Pack, PackRun } from "@/api/packs";
import { fail, ok, renderPage } from "@/test/renderPage";
import { nearbyLink, OpenNearby } from "./Nearby";
import PacksPanel, { rightsOf } from "./PacksPanel";

const text = (en: string) => ({ en, ko: en });
const memo: Pack = {
  manifest: {
    id: "memo", version: "1.0.0", kind: "native", license: "MIT", name: text("Memo"), description: text("Memos."),
    capabilities: { nearby: { page: "phone" } },
    actions: [{ name: "receive", title: text("Receive"), description: text("Opens memos."), inputs: [{ slot: "memos", media_types: ["application/octet-stream"], required: true, many: true }], input: { type: "object", properties: {} } }],
  },
  publisher: "Lattice AI", installed: true, enabled: true, agreed: true, rights: "r", hosts: [], update: null, previous: false, ui: null, approvals: {}, problem: null,
};
const page: NearbyPage = { pack: "memo", origin: "https://desk.local:4855", numeric: "https://192.168.0.2:4855", seconds: 1700 };
const box: NearbyBox = { id: "b".repeat(64), pack: "memo", label: "Phone", items: [{ id: "000000000001", size: 2000 }] };
const qr = { size: 2, path: "M0 0h1v1h-1z" };
const sees = (on: NearbyPage | null, boxes: NearbyBox[] = []) => vi.spyOn(api, "seeNearby").mockResolvedValue(ok({ on, boxes }) as never);
const runs = (output: unknown) => {
  const run: PackRun = { id: "run1", pack: "memo", action: "receive", permille: 1000, message: "", status: "done", result: { output, files: [], proposals: [], effects: [] } };
  vi.spyOn(api, "getPackRun").mockResolvedValue(ok({ run, questions: [] }) as never);
  return vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "run1" }) as never);
};
const opened = async () => {
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
};

beforeEach(() => {
  vi.spyOn(api, "listPacks").mockResolvedValue(ok({ packs: [memo] }) as never);
  vi.spyOn(api, "listPackKeys").mockResolvedValue(ok({ keys: [] }) as never);
  vi.spyOn(api, "listPackRuns").mockResolvedValue(ok({ runs: [] }) as never);
});
afterEach(() => vi.restoreAllMocks());

it("switches the page on for a time and off again, and shows how to trust it", async () => {
  sees(null, [box, { ...box, id: "c".repeat(64), pack: "other", label: "Other" }]);
  const on = vi.spyOn(api, "openNearby").mockImplementation(async () => { sees(page); return ok({ on: page }) as never; });
  const off = vi.spyOn(api, "closeNearby").mockResolvedValue(fail("busy", {}) as never);
  vi.spyOn(api, "seeNearbyAuthority").mockResolvedValue(ok({ name: "desk.local", fingerprint: "AB:CD", page: { url: `${page.numeric}/authority.crt`, qr } }) as never);
  const remove = vi.spyOn(api, "removeNearbyBox").mockResolvedValue(ok({}) as never);
  await opened();
  const card = screen.getByRole("region", { name: "Open on a nearby device" });
  fireEvent.click(await within(card).findByRole("button", { name: "Unlink Phone" }));
  expect(remove).toHaveBeenCalledWith(box.id);
  expect(within(card).queryByText("Other")).toBeNull();
  fireEvent.change(within(card).getByLabelText("How long it stays open"), { target: { value: "15" } });
  fireEvent.click(within(card).getByRole("button", { name: "Open the page" }));
  expect(await within(card).findByText("Open at https://desk.local:4855. It goes off in 29 minutes.")).toBeTruthy();
  expect(on).toHaveBeenCalledWith("memo", 15);
  fireEvent.click(within(card).getByRole("button", { name: "Put the certificate on a new device" }));
  expect(await within(card).findByText("AB:CD")).toBeTruthy();
  expect(within(card).getByRole("img", { name: `${page.numeric}/authority.crt` })).toBeTruthy();
  fireEvent.click(within(card).getByRole("button", { name: "Close it now" }));
  expect(await within(card).findByRole("alert")).toBeTruthy();
  expect(off).toHaveBeenCalled();
});

it("shows a code for the device instead of the secret in a result", async () => {
  sees(page);
  const secret = "key=topsecret";
  const start = runs({ nearby: { box: box.id, fragment: secret, label: "Phone", file: 0 } });
  const link = vi.spyOn(api, "linkNearby").mockResolvedValueOnce(fail("the page is off", { url: "", qr: null }) as never)
    .mockResolvedValue(ok({ url: `${page.origin}/page/index.html#box=1`, qr }) as never);
  vi.spyOn(api, "sendPackFile").mockResolvedValue(ok({ file: "f1", size: 1 }) as never);
  await opened();
  fireEvent.change(screen.getByLabelText(/Memos/), { target: { files: [new File(["x"], "a.bin", { type: "application/octet-stream" })] } });
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  await waitFor(() => expect(start).toHaveBeenCalled());
  const show = await screen.findByRole("button", { name: "Show the code for the device" });
  await waitFor(() => expect((show as HTMLButtonElement).disabled).toBe(false));
  expect(screen.queryByText(/topsecret/)).toBeNull();
  fireEvent.click(show);
  expect(await screen.findByText(/the page is off/)).toBeTruthy();
  fireEvent.click(show);
  expect(await screen.findByText(/holds a secret key/)).toBeTruthy();
  expect(link).toHaveBeenCalledWith({ box: box.id, fragment: secret, label: "Phone", share: { run: "run1", index: 0 } });
});

it("hands over what a device sent and deletes it once it was read", async () => {
  sees(null, [box]);
  const take = vi.spyOn(api, "takeNearbyItem").mockResolvedValue(ok({ file: "f7", size: 2000 }) as never);
  const remove = vi.spyOn(api, "removeNearbyItem").mockResolvedValue(ok({}) as never);
  const start = runs({ memos: 1 });
  await opened();
  const received = await screen.findByRole("group", { name: "Items that a device sent" });
  const choice = within(received).getByRole("checkbox");
  fireEvent.click(choice);
  fireEvent.click(choice);
  expect((screen.getByRole("button", { name: "Run" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(choice);
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  await waitFor(() => expect(start.mock.calls[0]?.[1].files).toEqual([{ slot: "memos", file: "f7" }]));
  expect(take).toHaveBeenCalledWith(box.id, "000000000001");
  await waitFor(() => expect(remove).toHaveBeenCalledWith(box.id, "000000000001"));
});

it("tells the right and reads only a complete link", () => {
  expect(rightsOf(memo.manifest, "en")).toEqual(["Opens one page to your devices on the same network while you switch it on."]);
  for (const output of [null, {}, { nearby: {} }, { nearby: { box: "a" } }]) expect(nearbyLink("r", output)).toBeNull();
  expect(nearbyLink("r", { nearby: { box: "a", fragment: "f" } })).toEqual({ box: "a", fragment: "f", label: "" });
});

const silent = { ...fail("", {}), error: undefined } as never;

it("shows an address without a picture, a device without a name and a failure without a reason", async () => {
  sees(page, [{ ...box, label: "" }]);
  vi.spyOn(api, "closeNearby").mockResolvedValue(silent);
  vi.spyOn(api, "seeNearbyAuthority").mockResolvedValue(ok({ name: "desk.local", fingerprint: "AB:CD", page: { url: page.numeric, qr: null } }) as never);
  await opened();
  const card = screen.getByRole("region", { name: "Open on a nearby device" });
  expect(await within(card).findByRole("button", { name: "Unlink bbbbbbbb" })).toBeTruthy();
  expect((await screen.findByRole("group", { name: "Items that a device sent" })).textContent).toContain("bbbbbbbb");
  fireEvent.click(within(card).getByRole("button", { name: "Put the certificate on a new device" }));
  expect(await within(card).findByText(page.numeric)).toBeTruthy();
  expect(within(card).queryByRole("img")).toBeNull();
  fireEvent.click(within(card).getByRole("button", { name: "Close it now" }));
  expect((await within(card).findByRole("alert")).textContent).toBeTruthy();
});

it("asks to open the page before it shows a code, and tells a failure without a reason", async () => {
  const see = sees(null);
  const link = vi.spyOn(api, "linkNearby").mockResolvedValue(silent);
  const { client } = renderPage(<OpenNearby link={{ box: "b", fragment: "f", label: "" }} />, { language: "en" });
  const show = screen.getByRole("button", { name: "Show the code for the device" }) as HTMLButtonElement;
  await waitFor(() => expect(see).toHaveBeenCalled());
  expect(show.disabled).toBe(true);
  expect(show.nextElementSibling?.textContent).toBeTruthy();
  see.mockResolvedValue(ok({ on: page, boxes: [] }) as never);
  await client.invalidateQueries();
  await waitFor(() => expect(show.disabled).toBe(false));
  fireEvent.click(show);
  expect((await screen.findByRole("alert")).textContent).toBeTruthy();
  expect(link).toHaveBeenCalledTimes(1);
});

it("does not start when a received item cannot be taken", async () => {
  sees(null, [box]);
  vi.spyOn(api, "takeNearbyItem").mockResolvedValue(fail("the item is gone", { file: "", size: 0 }) as never);
  const start = runs({});
  await opened();
  fireEvent.click(within(await screen.findByRole("group", { name: "Items that a device sent" })).getByRole("checkbox"));
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(await screen.findByText(/the item is gone/)).toBeTruthy();
  expect(start).not.toHaveBeenCalled();
});
