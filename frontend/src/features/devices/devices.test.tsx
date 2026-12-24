import { act as settle, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { collectionsApi } from "@/api/collections";
import * as api from "@/api/devices";
import { type DeviceOverview, devicesApi, type PairedDevice } from "@/api/devices";
import { fail, ok, renderPage } from "@/test/renderPage";
import { DevicesCard } from "./DevicesCard";
import DevicesPanel from "./DevicesPanel";

const device = (change: Partial<PairedDevice> = {}): PairedDevice => ({
  id: "b2", name: "Laptop", fingerprint: "AB12", revoked: false, paired_at: 1_798_000_000, seen_at: null, relay: null, last: null, ...change,
});
const share = (change = {}) => ({ id: "s1", name: "Home", policy: { days: null, collections: null }, members: ["b2"], documents: 7, waiting: 0, conflicts: 0, ...change });
const overview = (change: Partial<DeviceOverview> = {}): DeviceOverview => ({
  settings: { enabled: true, name: "Desk", address: "0.0.0.0", port: 4100, work_for_others: false, ask_others: true, files_mb: 1024 },
  reach: { state: "on", address: "0.0.0.0:4100" }, key_store: "keychain", device: { id: "a1", fingerprint: "FF00" }, pairing: { stage: "none" },
  devices: [], shares: [], offers: [], runs: [], leaving: [], files_used: 0, work: { here_micros: null, there_micros: {}, done_elsewhere: 0 }, ...change,
});

type Calls = Record<keyof typeof devicesApi, ReturnType<typeof vi.fn>>;
let calls: Calls;
const show = async (seen: DeviceOverview, mode: "basic" | "advanced" = "advanced") => {
  calls.overview.mockResolvedValue(ok(seen));
  const page = renderPage(<DevicesPanel />, { language: "en", mode });
  await screen.findByText("Connection");
  return page;
};
const press = (name: string | RegExp) => settle(async () => { fireEvent.click(screen.getByRole("button", { name })); });
const fill = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

beforeEach(() => {
  calls = {} as Calls;
  for (const name of Object.keys(devicesApi) as Array<keyof typeof devicesApi>) {
    calls[name] = vi.spyOn(devicesApi, name).mockResolvedValue(ok({}) as never) as never;
  }
  vi.spyOn(collectionsApi, "list").mockResolvedValue(ok({ collections: [{ id: "c1", name: "Tea" }, { id: "c2", name: "Cake" }] }) as never);
});
afterEach(() => vi.restoreAllMocks());

describe("paired devices", () => {
  it("asks for nothing until a person opens the card", async () => {
    calls.overview.mockResolvedValue(fail("Only an administrator can manage devices.", {}, 403));
    renderPage(<DevicesCard />, { language: "en" });
    expect(calls.overview).not.toHaveBeenCalled();
    await press("Manage devices");
    expect((await screen.findByRole("alert")).textContent).toBe("Only an administrator can manage devices.");
    await press("Close");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("starts turned off and shows only what is needed to turn it on", async () => {
    const off = overview({ reach: { state: "off" }, device: null });
    off.settings.enabled = false;
    await show(off, "basic");
    expect(screen.queryByText("Pair a device")).toBeNull();
    expect(screen.queryByLabelText("Address to listen on")).toBeNull();
    fill("Name of this device", "Studio");
    await press("Turn on");
    expect(calls.settings).toHaveBeenCalledWith({ name: "Studio", enabled: true });
  });

  it("changes the connection, keeps what was typed when that fails and tells why it is blocked", async () => {
    await show(overview({ reach: { state: "blocked", reason: "offline" }, key_store: "file" }));
    expect(screen.getByText("offline")).toBeTruthy();
    expect(screen.getByText(/in a file only you can read/)).toBeTruthy();
    calls.settings.mockResolvedValueOnce(fail("", {}));
    fill("Address to listen on", "10.0.0.2");
    fill("Port (0 picks one)", "5000");
    fill(/Space for fetched originals/, "64");
    await press("Save");
    expect(screen.getByRole("alert").textContent).toBe("This could not be finished.");
    expect((screen.getByLabelText("Address to listen on") as HTMLInputElement).value).toBe("10.0.0.2");
    await press("Save");
    expect(calls.settings).toHaveBeenLastCalledWith({ address: "10.0.0.2", port: 5000, files_mb: 64 });
    expect(screen.queryByRole("alert")).toBeNull();
    await press("Turn off");
    expect(calls.settings).toHaveBeenLastCalledWith({ enabled: false });
  });

  it("shows a code or takes one", async () => {
    await show(overview());
    await press("Sync now");
    expect(calls.sync).toHaveBeenCalled();
    await press("Show a code");
    expect(calls.showCode).toHaveBeenCalled();
    calls.enterCode.mockResolvedValueOnce(fail("no", {}));
    fill("Code from the other device", " abc ");
    await press("Pair");
    expect(calls.enterCode).toHaveBeenCalledWith("abc");
    const field = screen.getByLabelText("Code from the other device") as HTMLInputElement;
    expect(field.value).toBe(" abc ");
    await press("Pair");
    expect(field.value).toBe("");
  });

  it("shows the code as text and picture and can stop", async () => {
    const page = await show(overview({ pairing: { stage: "code", code: "lattice", seconds: 170, qr: { size: 21, path: "M0 0h1v1h-1z" } } }));
    expect(screen.getByRole("img", { name: "Pairing code as a QR code" })).toBeTruthy();
    fireEvent.focus(screen.getByLabelText("Pairing code"));
    await press("Cancel");
    expect(calls.endPairing).toHaveBeenCalled();
    page.unmount();
    await show(overview({ pairing: { stage: "code", code: "lattice", seconds: 170, qr: null } }));
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("lets a person compare the digits", async () => {
    const page = await show(overview({ pairing: { stage: "compare", digits: "123456", name: "Laptop" } }));
    expect(screen.getByLabelText("Digits to compare").textContent).toBe("123456");
    await press("They match");
    expect(calls.confirm).toHaveBeenCalledWith("123456");
    await press("They differ");
    expect(calls.endPairing).toHaveBeenCalled();
    page.unmount();
    await show(overview({ pairing: { stage: "waiting", digits: "123456", name: "Laptop" } }));
    expect(screen.getByText("Waiting for the other device to confirm.")).toBeTruthy();
  });

  it("tells how pairing ended", async () => {
    const page = await show(overview({ pairing: { stage: "paired", name: "Laptop" } }));
    expect(screen.getByText("Laptop is paired.")).toBeTruthy();
    page.unmount();
    await show(overview({ pairing: { stage: "failed", reason: "expired" } }));
    expect(screen.getByRole("alert").textContent).toMatch(/time ran out/);
  });

  it("lists devices and revokes one after a question", async () => {
    const last = { at: 1_798_000_100, ok: true, relayed: false, sent: 2, received: 3, error: null };
    await show(overview({ devices: [
      device(), device({ id: "c3", name: "Mini", last }), device({ id: "d4", name: "Old", revoked: true, last }),
      device({ id: "e5", name: "Far", last: { ...last, ok: false, relayed: true, error: "unreachable" } }),
    ] }), "basic");
    for (const text of ["Not synced yet", "Synced", "Revoked", "Not reached"]) expect(screen.getByText(text)).toBeTruthy();
    expect(screen.getByText(/through the relay.*did not answer/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Relay" })).toBeNull();
    const row = within(screen.getByText("Laptop").closest("li")!);
    fireEvent.click(row.getByRole("button", { name: "Revoke" }));
    fireEvent.click(row.getByRole("button", { name: "Cancel" }));
    fireEvent.click(row.getByRole("button", { name: "Revoke" }));
    await settle(async () => { fireEvent.click(row.getByRole("button", { name: "Revoke" })); });
    expect(calls.revoke).toHaveBeenCalledWith("b2");
  });

  it("makes a relay room, joins one and removes it", async () => {
    const save = vi.spyOn(api, "saveBlob").mockReturnValue();
    const plain = await show(overview({ devices: [device()] }));
    await press("Relay");
    expect(screen.queryByRole("button", { name: "Remove relay" })).toBeNull();
    plain.unmount();
    await show(overview({ devices: [device({ relay: "https://relay.example" })] }));
    await press("Relay");
    calls.makeRelay.mockResolvedValueOnce(ok({ invite: "latticerelay1:x", config: { listen: "0.0.0.0:443" } }));
    const form = () => within(screen.getByLabelText(/Relay address/).closest("form")!).getByRole("button", { name: "Save" });
    fill(/Relay address/, "https://relay.example");
    await settle(async () => { fireEvent.click(form()); });
    expect(calls.makeRelay).toHaveBeenCalledWith("b2", "https://relay.example");
    expect(screen.getByText("latticerelay1:x")).toBeTruthy();
    await press("Save relay.json");
    expect(save.mock.calls[0]![1]).toBe("relay.json");
    calls.joinRelay.mockResolvedValueOnce(fail("no", {}));
    fill(/Relay address/, "latticerelay1:y");
    await settle(async () => { fireEvent.click(form()); });
    expect(screen.getByText("latticerelay1:x")).toBeTruthy();
    calls.joinRelay.mockResolvedValueOnce(ok({ invite: null, config: null }));
    await settle(async () => { fireEvent.click(form()); });
    expect(calls.joinRelay).toHaveBeenLastCalledWith("b2", "latticerelay1:y");
    expect(screen.queryByText("latticerelay1:x")).toBeNull();
    await press("Remove relay");
    expect(calls.dropRelay).toHaveBeenCalledWith("b2");
  });

  it("shares all or only chosen collections", async () => {
    await show(overview({ devices: [device()] }));
    await press("Share with Laptop");
    calls.share.mockResolvedValueOnce(fail("no", {}));
    await press("Start sharing");
    expect(calls.share).toHaveBeenLastCalledWith("b2", "", { days: null, collections: null });
    fireEvent.click(screen.getByLabelText("Only chosen collections"));
    fireEvent.click(await screen.findByLabelText("Tea"));
    fireEvent.click(screen.getByLabelText("Cake"));
    fireEvent.click(screen.getByLabelText("Tea"));
    fill(/Only the last days/, "30");
    await press("Start sharing");
    expect(calls.share).toHaveBeenLastCalledWith("b2", "", { days: 30, collections: ["c2"] });
    expect(screen.queryByRole("button", { name: "Start sharing" })).toBeNull();
  });

  it("accepts and declines offers", async () => {
    await show(overview({ offers: [{ id: "o1", name: "Lab", from: "Laptop" }] }));
    await press("Accept");
    await press("Decline");
    expect(calls.accept).toHaveBeenCalledWith("o1");
    expect(calls.decline).toHaveBeenCalledWith("o1");
  });

  it("changes a share, writes exchange files and stops", async () => {
    vi.spyOn(collectionsApi, "list").mockResolvedValue(ok({ collections: [] }) as never);
    const write = vi.spyOn(api, "writePack").mockResolvedValue(ok({}) as never);
    await show(overview({ devices: [device(), device({ id: "c3", name: "Mini" })], shares: [share({ policy: { days: 7, collections: ["gone"] }, waiting: 2 })] }));
    expect(screen.getByText(/Laptop · 7 items.*2 waiting/)).toBeTruthy();
    await press("Share with Mini");
    await press("Share with Mini");
    await press("What to send");
    expect(await screen.findByText("There are no saved collections.")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Everything that is not private"));
    const choice = () => within(screen.getByLabelText(/Only the last days/).closest("form")!).getByRole("button", { name: "Save" });
    calls.choose.mockResolvedValueOnce(fail("no", {}));
    await settle(async () => { fireEvent.click(choice()); });
    await settle(async () => { fireEvent.click(choice()); });
    expect(calls.choose).toHaveBeenLastCalledWith("s1", { days: 7, collections: null });
    expect(screen.queryByLabelText(/Only the last days/)).toBeNull();
    await press("Original files");
    await press("Original files");
    await press("Export changes");
    await press("Export everything");
    expect(write.mock.calls).toEqual([["s1", "Home", false], ["s1", "Home", true]]);
    await press("Stop sharing");
    await press("Stop sharing");
    expect(calls.leave).toHaveBeenCalledWith("s1");
  });

  it("shows both versions of a document and keeps the chosen one", async () => {
    const branch = { branch: "x", changed_at: "2026-12-25T10:00:00.123", deleted: false, shown: true, title: "Guide", text: "tea" };
    calls.conflicts.mockResolvedValue(ok({ conflicts: [
      { document: "d1", title: "Guide", branches: [branch, { ...branch, branch: "y", deleted: true, shown: false }] }, { document: "d2", title: null, branches: [] },
    ] }));
    await show(overview({ devices: [device()], shares: [share({ conflicts: 2 })] }));
    await press("Compare versions");
    await screen.findByText("Untitled");
    expect(screen.getByText("Deleted in this version.")).toBeTruthy();
    await settle(async () => { fireEvent.click(screen.getAllByRole("button", { name: "Keep this version" })[1]!); });
    expect(calls.keep).toHaveBeenCalledWith("s1", "d1", "y");
  });

  it("fetches originals and reads an exchange file", async () => {
    calls.files.mockResolvedValueOnce(ok({ files: [{ node: "n1", title: "a.pdf" }, { node: "n2", title: null }] })).mockResolvedValue(ok({ files: [] }));
    await show(overview({ devices: [device()], shares: [share()] }));
    await press("Original files");
    await screen.findByText("a.pdf");
    await settle(async () => { fireEvent.click(screen.getAllByRole("button", { name: "Fetch" })[0]!); });
    expect(calls.fetchFile).toHaveBeenCalledWith("s1", "n1");
    expect(await screen.findByText("Every original is on this device.")).toBeTruthy();
    calls.readPack.mockResolvedValueOnce(ok({ edits: 4, changed: 3 }));
    const input = screen.getByLabelText(/Import an exchange file/);
    const file = new File(["x"], "changes.latticepack");
    await settle(async () => { fireEvent.change(input, { target: { files: [file] } }); });
    expect(calls.readPack).toHaveBeenCalledWith(file);
    expect(screen.getByText("Read 4 changes, 3 were new.")).toBeTruthy();
    await settle(async () => { fireEvent.change(input, { target: { files: [] } }); });
    expect(screen.queryByText("Read 4 changes, 3 were new.")).toBeNull();
  });

  it("leaves lists empty while they load or cannot be read", async () => {
    calls.files.mockReturnValue(new Promise(() => {}));
    vi.spyOn(collectionsApi, "list").mockReturnValue(new Promise(() => {}) as never);
    calls.conflicts.mockReturnValue(new Promise(() => {}));
    await show(overview({ devices: [device()], shares: [share({ conflicts: 1, policy: {} })] }));
    for (const name of ["Compare versions", "Original files", "What to send"]) await press(name);
    fireEvent.click(screen.getByLabelText("Only chosen collections"));
    expect(screen.getByText("There are no saved collections.")).toBeTruthy();
  });

  it("moves a waiting run and shows those on their way", async () => {
    const run = { id: "r1", name: "Report", status: "waiting_approval", created_at: "" };
    const page = await show(overview({ devices: [device()], shares: [share()], runs: [run], leaving: [{ device: "b2", name: "Digest" }] }));
    expect(screen.getByText("Digest: on its way to Laptop")).toBeTruthy();
    await press("Move to Laptop");
    expect(calls.moveRun).toHaveBeenCalledWith("s1", "r1", "b2");
    page.unmount();
    await show(overview({ devices: [device()], shares: [share()] }));
    expect(screen.queryByText("Continue elsewhere")).toBeNull();
  });

  it("shares work only when told to and shows what was measured", async () => {
    await show(overview({ devices: [device(), device({ id: "c3", name: "Mini" })], work: { here_micros: 15_400, there_micros: { b2: 250, c3: null }, done_elsewhere: 2 } }));
    expect(screen.getByText("Laptop: 0.3 ms per text")).toBeTruthy();
    expect(screen.getByText("Done elsewhere 2 times.")).toBeTruthy();
    await settle(async () => { fireEvent.click(screen.getByLabelText("Work for other devices")); });
    expect(calls.settings).toHaveBeenCalledWith({ work_for_others: true });
  });

  it("looks again while it is open", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      await show(overview({ pairing: { stage: "waiting", digits: "1", name: "x" } }));
      const before = calls.overview.mock.calls.length;
      await vi.advanceTimersByTimeAsync(1_100);
      await waitFor(() => expect(calls.overview.mock.calls.length).toBeGreaterThan(before));
    } finally {
      vi.useRealTimers();
    }
  });
});
