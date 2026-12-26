import * as React from "react";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/api/packs";
import * as speech from "@/api/speech";
import type { Pack, PackRun, Schema } from "@/api/packs";
import { useAppStore } from "@/store/appStore";
import { ok, fail, renderPage } from "@/test/renderPage";
import * as frames from "@/features/plugins/PluginFrame";
import { mediaTypeFor } from "./mediaTypes";
import { PackScreen } from "./PackScreen";
import PacksPanel, { rightsOf } from "./PacksPanel";
import { SchemaForm } from "./SchemaForm";
import { fromLines, initial, shapeOf } from "./schema";

const pack = (change: Partial<Pack> = {}): Pack => ({
  manifest: {
    id: "ledger", version: "1.0.0", kind: "wasm", license: "MIT",
    name: { en: "Ledger", ko: "장부" }, description: { en: "Keeps books.", ko: "장부를 적습니다." },
    capabilities: { store: { max_mib: 8, encrypted: true }, http: { methods: ["GET"], hosts: ["a.example"], user_hosts: true } },
    effects: [{ kind: "http.send", grade: "a4", title: { en: "Send", ko: "전송" } }],
    actions: [{
      name: "add", title: { en: "Add", ko: "추가" }, description: { en: "Adds a row.", ko: "행을 추가합니다." },
      inputs: [{ slot: "receipt", media_types: ["application/pdf"], required: true }],
      input: { type: "object", required: ["note", "count"], properties: {
        note: { type: "string" }, count: { type: "integer", default: 2 }, kind: { enum: ["cash", "card"] }, tags: { type: "array", items: { type: "string" } },
        rows: { type: "array", items: { type: "object", required: ["name"], properties: { name: { type: "string" } } } },
      } },
    }],
  },
  publisher: "Lattice AI", installed: true, enabled: true, agreed: true, rights: "r1", hosts: [], update: null, previous: false, ui: null, approvals: {}, problem: null,
  ...change,
});
const run = (change: Partial<PackRun>): PackRun => ({ id: "run1", pack: "ledger", action: "add", permille: 100, message: "", status: "running", ...change });
const shown = (...packs: Pack[]) => vi.spyOn(api, "listPacks").mockResolvedValue(ok({ packs }) as never);

beforeEach(() => {
  vi.spyOn(api, "listPackKeys").mockResolvedValue(ok({ keys: [] }) as never);
  vi.spyOn(api, "listPackRuns").mockResolvedValue(ok({ runs: [] }) as never);
});
afterEach(() => vi.restoreAllMocks());

describe("input forms", () => {
  it("starts every needed value empty", () => {
    const kinds: Schema[] = [{ enum: ["b", "a"] }, { type: "boolean" }, { type: "string", maxLength: 900 }, { type: "array", items: { type: "string" } }, { type: "integer" }];
    expect(kinds.map((kind) => initial(kind))).toEqual(["b", false, "", [], undefined]);
    expect(initial({ type: "object", properties: { a: { type: "string" } } })).toEqual({});
    expect(initial({ const: 3 })).toBe(3);
    expect(shapeOf({ type: "array" })).toBe("json");
  });

  it("changes each kind of value and leaves out what is optional and empty", () => {
    useAppStore.setState({ language: "en" } as never);
    const schema: Schema = { type: "object", required: ["word", "story", "mode", "inner"], properties: {
      word: { type: "string", description: "One word" }, extra: { type: "string" }, story: { type: "string", maxLength: 900 }, tale: { type: "string", maxLength: 900 },
      size: { type: "number" }, on: { type: "boolean" }, mode: { enum: ["x", "y"] }, pick: { enum: ["x", "y"] }, any: {}, set: { type: "object", default: { a: 1 } },
      marks: { type: "array", items: { type: "integer" } }, inner: { type: "object", properties: { deep: { type: "string" } } },
      parts: { type: "array", maxItems: 2, items: { enum: ["p", "q"] } },
    } };
    let value: unknown = { parts: ["p", "p"], marks: [1], on: true, set: { a: 1 } };
    const change = vi.fn((next: unknown) => { value = next; });
    const { rerender } = render(<SchemaForm id="f" schema={schema} value={value} onChange={change} />);
    const put = (label: RegExp | string, text: string) => {
      fireEvent.change(screen.getByLabelText(label), { target: { value: text } });
      rerender(<SchemaForm id="f" schema={schema} value={value} onChange={change} />);
    };
    expect(screen.getByText("One word")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Add an entry" }) as HTMLButtonElement).disabled).toBe(true);
    for (const [label, text] of [["Word", "w"], [/^Extra/, "e"], ["Story", "s"], [/^Tale/, "t"], [/^Size/, "2.5"], [/^Any/, "[1]"], ["Deep (optional)", "d"], ["Mode", "1"], [/^Pick/, "0"], [/^Marks/, "4\n5"]] as const) put(label, text);
    fireEvent.click(screen.getByLabelText(/^On/));
    rerender(<SchemaForm id="f" schema={schema} value={value} onChange={change} />);
    fireEvent.change(document.getElementById("f-parts-1")!, { target: { value: "1" } });
    rerender(<SchemaForm id="f" schema={schema} value={value} onChange={change} />);
    expect(value).toEqual({ word: "w", extra: "e", story: "s", tale: "t", size: 2.5, on: false, any: [1], inner: { deep: "d" }, mode: "y", pick: "x", marks: [4, 5], parts: ["p", "q"], set: { a: 1 } });
    fireEvent.click(screen.getAllByRole("button", { name: "Remove the entry" })[0]!);
    rerender(<SchemaForm id="f" schema={schema} value={value} onChange={change} />);
    for (const [label, text] of [["Word", ""], [/^Extra/, ""], ["Story", ""], [/^Tale/, ""], [/^Size/, ""], [/^Any/, " "], [/^Pick/, ""]] as const) put(label, text);
    expect(value).toEqual({ word: "", story: "", on: false, inner: { deep: "d" }, mode: "y", marks: [4, 5], parts: ["q"], set: { a: 1 } });
    put(/^Any/, "{");
    expect(screen.getByText("This is not valid JSON.")).toBeTruthy();
    expect(value).toMatchObject({ any: "{" });
  });

  it("chooses a control for each kind of value and starts with its defaults", () => {
    const shapes: Array<[Schema, string]> = [
      [{ type: "string" }, "text"], [{ type: "string", maxLength: 5000 }, "long"], [{ type: "integer" }, "number"], [{ type: "boolean" }, "flag"],
      [{ enum: ["a"] }, "choice"], [{ const: "a" }, "choice"], [{ type: "array", items: { type: "number" } }, "lines"],
      [{ type: "array", items: { type: "array" } }, "json"], [{ anyOf: [] }, "json"], [{ type: "object" }, "json"], [{}, "json"],
    ];
    for (const [schema, shape] of shapes) expect(shapeOf(schema)).toBe(shape);
    expect(initial(pack().manifest.actions[0]!.input)).toEqual({ note: "", count: 2 });
    expect(fromLines("1\n\n2.5\nx", { type: "number" })).toEqual([1, 2.5, "x"]);
    expect(fromLines("1\n2", { type: "string" })).toEqual(["1", "2"]);
  });

  it("names a file so that the pack accepts it", () => {
    expect(mediaTypeFor({ name: "a.pdf", type: "" }, ["application/pdf"])).toBe("application/pdf");
    expect(mediaTypeFor({ name: "a.wav", type: "audio/wav" }, ["audio/*"])).toBe("audio/wav");
    expect(mediaTypeFor({ name: "a.edl", type: "" }, ["application/octet-stream", "text/plain"])).toBe("application/octet-stream");
    expect(mediaTypeFor({ name: "a.edl", type: "" }, ["text/*", "text/plain"])).toBe("text/plain");
    expect(mediaTypeFor({ name: "a", type: "" }, ["text/*"])).toBe("application/octet-stream");
  });
});

it("shows every right before a pack is turned on", async () => {
  shown(pack({ enabled: false, agreed: false }));
  const enable = vi.spyOn(api, "enablePack").mockResolvedValue(ok({}) as never);
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Check rights and turn on" }));
  const consent = screen.getByRole("region", { name: "What Ledger asks for" });
  for (const text of ["a.example", "addresses that you add", "encrypted records", "Asks you every time: Send"]) {
    expect(within(consent).getByText(text, { exact: false })).toBeTruthy();
  }
  fireEvent.click(within(consent).getByRole("button", { name: "Agree and turn on" }));
  await waitFor(() => expect(enable).toHaveBeenCalledWith("ledger", "r1"));
});

it("marks an experimental pack and warns before it is turned on", async () => {
  shown(pack({ enabled: false, agreed: false, manifest: { ...pack().manifest, labs: true } }));
  renderPage(<PacksPanel />, { language: "en" });
  expect(await screen.findByText("Experimental")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Check rights and turn on" }));
  expect(within(screen.getByRole("region")).getByText(/is an experiment/)).toBeTruthy();
});

it("lists the rights of every kind, or tells that there are none", () => {
  const native = { devices: ["usb"], apps: ["blender"], loopback: true, streams: ["mqtt"], child_processes: ["lldb"], gpu: true, inference: ["m"] };
  const manifest = { ...pack().manifest, effects: [{ kind: "x", grade: "a3", title: { en: "Draft", ko: "초안" } }], capabilities: { graph: true, documents: ["text"], model: true, native } };
  expect(rightsOf(manifest, "en")).toHaveLength(12);
  expect(rightsOf({ ...manifest, effects: [], capabilities: {} }, "ko")).toHaveLength(1);
  expect(rightsOf({ ...manifest, effects: [], capabilities: { store: { max_mib: 4 } } }, "en")).toEqual(["Keeps records of its own, up to 4 MiB."]);
});

it("runs an action with its files, asks for approval and offers the result", async () => {
  shown(pack());
  vi.spyOn(api, "sendPackFile").mockResolvedValue(ok({ file: "f1", size: 3 }) as never);
  const start = vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "run1" }) as never);
  const answer = vi.spyOn(api, "answerPackQuestion").mockResolvedValue(ok({}) as never);
  const save = vi.spyOn(api, "savePackFile").mockResolvedValue({ ok: false, error: "disk full" });
  const question = { id: "q1", run: "run1", kind: "http.send", grade: "a4", summary: "POST https://a.example", payload: { bytes: 3 } };
  const result = { output: { total: 3, rows: [{ name: "x", ok: true }], raw: [1, 2], none: null }, files: [{ name: "out.csv", media_type: "text/csv", size: 1, sha256: "" }], proposals: [{}], effects: [] };
  const look = vi.spyOn(api, "getPackRun")
    .mockResolvedValueOnce(ok({ run: run({ message: "Reading" }), questions: [question] }) as never)
    .mockResolvedValue(ok({ run: run({ status: "done", result }), questions: [] }) as never);
  const { container } = renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  const go = screen.getByRole("button", { name: "Run" }) as HTMLButtonElement;
  expect(go.disabled).toBe(true);
  fireEvent.change(container.querySelector('form input[type="file"]')!, { target: { files: [new File(["pdf"], "r.pdf")] } });
  fireEvent.change(screen.getByLabelText("Note"), { target: { value: "lunch" } });
  fireEvent.change(screen.getByLabelText(/^Kind/), { target: { value: "1" } });
  fireEvent.change(screen.getByLabelText(/^Tags/), { target: { value: "a\nb" } });
  fireEvent.click(screen.getByRole("button", { name: "Add an entry" }));
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "x" } });
  fireEvent.click(go);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  expect(answer).toHaveBeenCalledWith("q1", true);
  expect(start.mock.calls[0]).toMatchObject(["ledger", {
    action: "add", locale: "en", files: [{ slot: "receipt", file: "f1" }], input: { note: "lunch", count: 2, kind: "card", tags: ["a", "b"], rows: [{ name: "x" }] },
  }]);
  expect(await screen.findByText("1 suggestions wait in the review queue.")).toBeTruthy();
  expect(look).toHaveBeenCalledTimes(2);
  expect(screen.getByRole("columnheader", { name: "Name" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Save out.csv" }));
  expect(await screen.findByText("disk full")).toBeTruthy();
  expect(save).toHaveBeenCalledWith("run1", 0, "out.csv");
  expect(start).toHaveBeenCalledTimes(1);
});

it("tells why a run failed and lets the owner stop one", async () => {
  const plain = pack();
  plain.manifest.actions = [{ ...plain.manifest.actions[0]!, inputs: [] }, { ...plain.manifest.actions[0]!, name: "sum", title: { en: "Sum", ko: "합계" }, inputs: [{ slot: "notes", media_types: ["text/*"] }] }];
  shown(plain);
  vi.spyOn(api, "startPack").mockResolvedValueOnce(fail("Turned off", { run: "" }) as never).mockResolvedValue(ok({ run: "run1" }) as never);
  const cancel = vi.spyOn(api, "cancelPackRun").mockResolvedValue(ok({}) as never);
  let current = run({});
  vi.spyOn(api, "getPackRun").mockImplementation(async () => ok({ run: current, questions: [] }) as never);
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  fireEvent.change(screen.getByLabelText("What to do"), { target: { value: "sum" } });
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(await screen.findByText("Turned off")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
  expect(cancel).toHaveBeenCalledWith("run1");
  current = run({ status: "failed", error: { code: "cancelled", message: "" } });
  expect(await screen.findByText("The run was stopped.")).toBeTruthy();
});

it("installs, updates, limits and removes packs", async () => {
  shown(pack({ update: "1.1.0" }), pack({ installed: false, enabled: false, agreed: false, manifest: { ...pack().manifest, id: "maps", name: { en: "Maps", ko: "지도" } } }));
  const install = vi.spyOn(api, "installPack").mockResolvedValue(ok({ pack: "", version: "" }) as never);
  const hosts = vi.spyOn(api, "setPackHosts").mockResolvedValue(fail("Bad host", {}) as never);
  const remove = vi.spyOn(api, "removePack").mockResolvedValue(ok({}) as never);
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Update to 1.1.0" }));
  expect(install).toHaveBeenCalledWith({ pack: "ledger" });
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  await waitFor(() => expect(install).toHaveBeenCalledWith({ pack: "maps" }));
  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  fireEvent.change(screen.getByLabelText("Addresses it may connect to"), { target: { value: " b.example \n" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(hosts).toHaveBeenCalledWith("ledger", ["b.example"]);
  expect(await screen.findByText("Bad host")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  fireEvent.click(screen.getByLabelText("Also delete the records it kept"));
  fireEvent.click(within(screen.getByRole("group")).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(remove).toHaveBeenCalledWith("ledger", true));
  fireEvent.change(screen.getByLabelText("Find a pack"), { target: { value: "zzz" } });
  expect(screen.getByText("No pack matches.")).toBeTruthy();
});

it("installs a bundle of a trusted publisher and takes trust back", async () => {
  shown();
  vi.spyOn(api, "listPackKeys").mockResolvedValue(ok({ keys: [{ public_key: "a".repeat(64), publisher: "Friend" }] }) as never);
  const preview = vi.spyOn(api, "previewBundle").mockResolvedValueOnce(fail("Unknown key", { bundle: "", pack: null }) as never).mockResolvedValue(ok({ bundle: "b1", pack: pack() }) as never);
  const install = vi.spyOn(api, "installPack").mockResolvedValueOnce(fail("Older", {}) as never).mockResolvedValue(ok({ pack: "", version: "" }) as never);
  const trust = vi.spyOn(api, "trustPackKey").mockResolvedValue(ok({}) as never);
  const revoke = vi.spyOn(api, "revokePackKey").mockResolvedValue(ok({}) as never);
  renderPage(<PacksPanel />, { language: "en" });
  const input = await screen.findByLabelText("Install from a pack file");
  const file = new File(["x"], "a.latticepack");
  fireEvent.change(input, { target: { files: [file] } });
  expect(await screen.findByText("Unknown key")).toBeTruthy();
  fireEvent.change(input, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Install" }));
  await waitFor(() => expect(install).toHaveBeenCalledWith({ bundle: "b1" }));
  expect(await screen.findByText("Older")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Install" })).toBeNull());
  expect(preview).toHaveBeenCalledTimes(2);
  fireEvent.change(screen.getByLabelText("Name of the publisher"), { target: { value: "Team" } });
  fireEvent.change(screen.getByLabelText("Public key (64 characters)"), { target: { value: "B".repeat(64) } });
  fireEvent.click(screen.getByRole("button", { name: "Add the publisher" }));
  await waitFor(() => expect(trust).toHaveBeenCalledWith({ public_key: "b".repeat(64), publisher: "Team" }));
  fireEvent.click(await screen.findByRole("button", { name: "Stop trusting Friend" }));
  expect(revoke).toHaveBeenCalledWith("a".repeat(64));
});

it("tells why a file was not taken and what a finished or lost run gave", async () => {
  const odd = pack();
  odd.manifest.actions = [{ ...odd.manifest.actions[0]!, inputs: [{ slot: "notes", media_types: ["text/*"], many: true }] }];
  shown(odd);
  const send = vi.spyOn(api, "sendPackFile").mockResolvedValueOnce(fail("Too large", { file: "", size: 0 }) as never).mockResolvedValue({ ...fail("", {}), error: undefined } as never);
  const look = vi.spyOn(api, "getPackRun");
  vi.spyOn(api, "startPack").mockResolvedValueOnce({ ...fail("", { run: "" }), error: undefined } as never).mockImplementation(async () => ok({ run: `run${look.mock.calls.length}` }) as never);
  const { container } = renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  const file = container.querySelector('form input[type="file"]')!;
  const go = () => fireEvent.click(screen.getByRole("button", { name: "Run" }));
  fireEvent.change(file, { target: { files: [new File(["x"], "a.txt")] } });
  go();
  expect(await screen.findByText("Too large")).toBeTruthy();
  go();
  expect(await screen.findByText("That did not work.")).toBeTruthy();
  expect(send).toHaveBeenCalledTimes(2);
  fireEvent.change(file, { target: { files: null } });
  go();
  await waitFor(() => expect(api.startPack).toHaveBeenCalledTimes(1));
  expect(await screen.findByText("That did not work.")).toBeTruthy();
  look.mockResolvedValueOnce(fail("busy", {}) as never).mockResolvedValueOnce(fail("gone", {}, 404) as never);
  go();
  expect(await screen.findByText("Nothing was found.")).toBeTruthy();
  look.mockResolvedValueOnce(ok({ run: run({ status: "failed" }), questions: [] }) as never);
  go();
  expect(await screen.findByText("That did not work.")).toBeTruthy();
  look.mockResolvedValueOnce(ok({ run: run({ status: "done", result: { output: null, files: [], proposals: [], effects: [] } }), questions: [] }) as never);
  go();
  expect(await screen.findByText("Done.")).toBeTruthy();
  look.mockResolvedValueOnce(ok({ run: run({ status: "done" }), questions: [] }) as never);
  go();
  await waitFor(() => expect(look).toHaveBeenCalledTimes(5));
  vi.spyOn(api, "savePackFile").mockResolvedValue({ ok: true });
  look.mockResolvedValueOnce(ok({ run: run({ status: "done", result: { output: "plain", files: [{ name: "a", media_type: "", size: 0, sha256: "" }], proposals: [], effects: [] } }), questions: [] }) as never);
  go();
  expect(await screen.findByText("plain")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Save a" }));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("refuses an effect, and stops looking when the panel is closed", async () => {
  const plain = pack();
  plain.manifest.actions = [{ ...plain.manifest.actions[0]!, inputs: undefined }];
  shown(plain);
  vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "run1" }) as never);
  const answer = vi.spyOn(api, "answerPackQuestion").mockResolvedValue(ok({}) as never);
  const question = { id: "q1", run: "run1", kind: "http.send", grade: "a4", summary: "Send", payload: null };
  let later: (seen: unknown) => void = () => undefined;
  vi.spyOn(api, "getPackRun").mockResolvedValueOnce(ok({ run: run({}), questions: [question] }) as never)
    .mockImplementation(() => new Promise((done) => { later = done as never; }));
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  fireEvent.click(await screen.findByRole("button", { name: "Refuse" }));
  expect(answer).toHaveBeenCalledWith("q1", false);
  await waitFor(() => expect(api.getPackRun).toHaveBeenCalledTimes(2));
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  later(ok({ run: run({ status: "done" }), questions: [] }));
  await Promise.resolve();
  expect(screen.queryByText("Done.")).toBeNull();
});

it("covers the rest of a pack's life", async () => {
  const empty = pack({ previous: true, problem: "no sandbox", manifest: { ...pack().manifest, id: "empty", actions: [], capabilities: {}, effects: undefined } });
  const ready = pack({ previous: true, manifest: { ...pack().manifest, actions: [] , capabilities: { native: { streams: ["imap"] } } } });
  const closed = pack({ manifest: { ...pack().manifest, id: "closed", name: { en: "Closed", ko: "닫힘" }, actions: [], capabilities: {} } });
  shown(empty, ready, closed);
  const rollback = vi.spyOn(api, "rollbackPack").mockResolvedValue({ ...fail("", {}), error: undefined } as never);
  const disable = vi.spyOn(api, "disablePack").mockResolvedValue(ok({}) as never);
  renderPage(<PacksPanel />, { language: "en", mode: "basic" });
  expect(await screen.findByText("no sandbox")).toBeTruthy();
  expect(screen.queryByText("Trusted publishers")).toBeNull();
  fireEvent.click(screen.getAllByRole("button", { name: "Previous version" })[0]!);
  expect(await screen.findByText("That did not work.")).toBeTruthy();
  expect(rollback).toHaveBeenCalled();
  fireEvent.click(screen.getAllByRole("button", { name: "Turn off" })[0]!);
  expect(disable).toHaveBeenCalled();
  fireEvent.click(screen.getAllByRole("button", { name: "Open" })[1]!);
  expect(screen.queryByLabelText("Addresses it may connect to")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  fireEvent.click(screen.getAllByRole("button", { name: "Open" })[0]!);
  expect(screen.getByLabelText("Addresses it may connect to")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  fireEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]!);
  fireEvent.click(within(screen.getByRole("group")).getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("group")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Check rights and turn on" }));
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("region")).toBeNull();
});

it("asks for consent after an installation and keeps asking when it fails", async () => {
  const off = { installed: false, enabled: false, agreed: false };
  vi.spyOn(api, "listPacks").mockResolvedValueOnce(ok({ packs: [pack(off)] }) as never).mockResolvedValue(ok({ packs: [pack({ enabled: false, agreed: false })] }) as never);
  vi.spyOn(api, "installPack").mockResolvedValueOnce(fail("No space", {}) as never).mockResolvedValue(ok({}) as never);
  vi.spyOn(api, "enablePack").mockResolvedValue(fail("Changed", {}) as never);
  vi.spyOn(api, "previewBundle").mockResolvedValue({ ...fail("", {}), error: undefined } as never);
  vi.spyOn(api, "trustPackKey").mockResolvedValue(fail("Bad key", {}) as never);
  vi.spyOn(api, "removePack").mockResolvedValue(fail("In use", {}) as never);
  renderPage(<PacksPanel />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Install" }));
  expect(await screen.findByText("No space")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Check rights and turn on" }));
  fireEvent.click(await screen.findByRole("button", { name: "Agree and turn on" }));
  expect(await screen.findByText("Changed")).toBeTruthy();
  const input = screen.getByLabelText("Install from a pack file");
  fireEvent.change(input, { target: { files: [] } });
  fireEvent.change(input, { target: { files: [new File(["x"], "a.latticepack")] } });
  expect(await screen.findByText("That did not work.")).toBeTruthy();
  fireEvent.change(screen.getByLabelText("Name of the publisher"), { target: { value: "Team" } });
  fireEvent.change(screen.getByLabelText("Public key (64 characters)"), { target: { value: "c".repeat(64) } });
  fireEvent.click(screen.getByRole("button", { name: "Add the publisher" }));
  expect(await screen.findByText("Bad key")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  fireEvent.click(within(screen.getByRole("group")).getByRole("button", { name: "Remove" }));
  expect(await screen.findByText("In use")).toBeTruthy();
});

describe("the screen of a pack", () => {
  const ui = { url: "http://127.0.0.1:4845/plugins/ledger/index.html", gzip_bytes: 10 };

  it("runs actions for the frame, asks the owner, and refuses a screen from elsewhere", async () => {
    useAppStore.setState({ language: "en" } as never);
    let work: NonNullable<React.ComponentProps<typeof frames.PluginFrame>["run"]> = async () => ({ ok: false, data: null });
    vi.spyOn(frames, "PluginFrame").mockImplementation(({ screen: one, run: act }) => {
      work = act!;
      return <p>{`${one.id}:${one.actions}`}</p>;
    });
    const start = vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "run1" }) as never);
    const look = vi.spyOn(api, "getPackRun");
    const answer = vi.spyOn(api, "answerPackQuestion").mockResolvedValue(ok({}) as never);
    const question = { id: "q1", run: "run1", kind: "http.send", grade: "a4", summary: "Send it?", payload: {} };
    const seen = (change: Partial<PackRun>, questions = [question]) => ok({ run: run(change), questions }) as never;

    const { rerender, unmount } = render(<PackScreen pack={pack({ ui })} />);
    expect(screen.getByText("ledger:add")).toBeTruthy();
    look.mockResolvedValueOnce(seen({}));
    let finish = (_: unknown) => {};
    look.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve as never; }));
    const done = work("add", { note: "a" });
    fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
    expect(answer).toHaveBeenCalledWith("q1", true);
    await waitFor(() => expect(look).toHaveBeenCalledTimes(2));
    finish(seen({ status: "done", result: { output: { total: 1 }, files: [], proposals: [], effects: [] } }));
    expect(await done).toEqual({ ok: true, data: { output: { total: 1 }, files: 0 } });
    expect(start.mock.calls[0]![1]).toMatchObject({ action: "add", input: { note: "a" }, files: [], locale: "en" });
    await waitFor(() => expect(screen.queryByText("Send it?")).toBeNull());

    look.mockResolvedValueOnce(seen({ status: "done" }, []));
    expect(await work("add", {})).toEqual({ ok: true, data: { output: undefined, files: 0 } });
    look.mockResolvedValueOnce(seen({ status: "failed" }, []));
    expect(await work("add", {})).toMatchObject({ ok: false });
    look.mockResolvedValueOnce(fail("gone", {}) as never);
    expect(await work("add", {})).toMatchObject({ ok: false });
    start.mockResolvedValueOnce(fail("off", {}) as never);
    expect(await work("add", {})).toMatchObject({ ok: false });

    rerender(<PackScreen pack={pack({ ui: { ...ui, gzip_bytes: 200_000 } })} />);
    expect(screen.getByRole("alert").textContent).toContain("120 KiB");
    rerender(<PackScreen pack={pack()} />);
    expect(screen.queryByRole("alert")).toBeNull();
    unmount();
    expect(await work("add", {})).toMatchObject({ ok: false });
  });

  it("is shown above the form of the pack", async () => {
    useAppStore.setState({ language: "en" } as never);
    shown(pack({ ui }));
    renderPage(<PacksPanel />, { language: "en" });
    fireEvent.click(await screen.findByRole("button", { name: "Open" }));
    expect(screen.getByTitle("Ledger plugin screen").getAttribute("src")).toBe(ui.url);
  });
});

it("offers the models a running pack needs", async () => {
  const model = { name: "cleaner", title: "Cleaner", kind: "pack", license: "MIT", source: "https://a.example", languages: [], installed: false, bytes: 1, installing: null, error: null, tasks: ["speech-enhancement"] };
  vi.spyOn(speech, "listSpeechModels").mockResolvedValue(ok({ available: true, reason: null, models: [model] }) as never);
  shown(pack({ manifest: { ...pack().manifest, actions: [], capabilities: { native: { inference: ["speech-enhancement"] } } } }));
  renderPage(<PacksPanel />, { language: "en", mode: "basic" });
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  expect(await screen.findByText("Cleaner")).toBeTruthy();
});
