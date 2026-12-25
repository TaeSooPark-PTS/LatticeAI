import { beforeEach, describe, expect, it, vi } from "vitest";
import { dispatcherCalls, jsonResponse, recordFetch } from "@/test/apiClientHarness";
import * as packs from "./packs";

const last = () => {
  const call = dispatcherCalls.at(-1)!;
  return [call.method, `${call.url.pathname}${call.url.search}`, call.body];
};

describe("packs over HTTP", () => {
  beforeEach(() => recordFetch(() => jsonResponse({ ok: true })));

  it("sends each request to its route", async () => {
    const order = { action: "a", input: {}, files: [], locale: "ko", utc_offset_minutes: 540 };
    const key = { public_key: "ab", publisher: "Friend" };
    const link = { box: "b", fragment: "f", label: "Phone" };
    const calls: Array<[Promise<unknown>, string, string, unknown]> = [
      [packs.listPacks(), "GET", "/api/packs", undefined],
      [packs.installPack({ pack: "p" }), "POST", "/api/packs/install", { pack: "p" }],
      [packs.enablePack("p", "r"), "POST", "/api/packs/installed/p/enable", { rights: "r" }],
      [packs.disablePack("p"), "POST", "/api/packs/installed/p/disable", {}],
      [packs.rollbackPack("p"), "POST", "/api/packs/installed/p/rollback", {}],
      [packs.setPackHosts("p", ["h"]), "POST", "/api/packs/installed/p/hosts", { hosts: ["h"] }],
      [packs.listSignIns("p"), "GET", "/api/packs/installed/p/sign-ins", undefined],
      [packs.keepSignIn("p", { name: "a", kind: "key", secret: "s", addresses: [] }), "POST", "/api/packs/installed/p/sign-ins", { name: "a", kind: "key", secret: "s", addresses: [] }],
      [packs.forgetSignIn("p", "a/b"), "DELETE", "/api/packs/installed/p/sign-ins/a%2Fb", undefined],
      [packs.removePack("p", true), "DELETE", "/api/packs/installed/p?records=true", undefined],
      [packs.startPack("p", order), "POST", "/api/packs/installed/p/runs", order],
      [packs.getPackRun("a/b"), "GET", "/api/packs/runs/a%2Fb", undefined],
      [packs.listPackRuns(), "GET", "/api/packs/runs", undefined],
      [packs.cancelPackRun("r"), "DELETE", "/api/packs/runs/r", undefined],
      [packs.answerPackQuestion("q", false), "POST", "/api/packs/questions/q", { approve: false }],
      [packs.listPackKeys(), "GET", "/api/packs/keys", undefined],
      [packs.trustPackKey(key), "POST", "/api/packs/keys", key],
      [packs.revokePackKey("ab"), "DELETE", "/api/packs/keys/ab", undefined],
      [packs.seeNearby(), "GET", "/api/packs/nearby", undefined],
      [packs.seeNearbyAuthority(), "GET", "/api/packs/nearby/authority", undefined],
      [packs.openNearby("p", 30), "POST", "/api/packs/nearby/on", { pack: "p", minutes: 30 }],
      [packs.closeNearby(), "POST", "/api/packs/nearby/off", {}],
      [packs.linkNearby(link), "POST", "/api/packs/nearby/links", link],
      [packs.removeNearbyBox("b/1"), "DELETE", "/api/packs/nearby/boxes/b%2F1", undefined],
      [packs.takeNearbyItem("b", "i/2"), "POST", "/api/packs/nearby/boxes/b/items/i%2F2", {}],
      [packs.removeNearbyItem("b", "i/2"), "DELETE", "/api/packs/nearby/boxes/b/items/i%2F2", undefined],
    ];
    await Promise.all(calls.map(([call]) => call));
    const sent = dispatcherCalls.map((call) => [call.method, `${call.url.pathname}${call.url.search}`, call.body]);
    for (const [, method, path, body] of calls) expect(sent).toContainEqual([method, path, body]);
  });

  it("sends files as they are and tells why one was refused", async () => {
    recordFetch(() => jsonResponse({ file: "f", size: 3 }));
    const file = new File(["abc"], "a b.txt", { type: "text/plain" });
    expect(await packs.sendPackFile(file)).toMatchObject({ ok: true, data: { file: "f", size: 3 } });
    expect(last().slice(0, 2)).toEqual(["POST", "/api/packs/files?name=a+b.txt&media_type=text%2Fplain"]);
    recordFetch(() => jsonResponse({ detail: "unknown key" }, 403));
    expect(await packs.previewBundle(file)).toMatchObject({ ok: false, status: 403, data: { pack: null } });
    recordFetch(() => new Response("broken", { status: 500 }));
    expect(await packs.previewBundle(file)).toMatchObject({ ok: false, status: 500 });
    recordFetch(() => { throw new Error("offline"); });
    expect(await packs.sendPackFile(file)).toMatchObject({ ok: false, status: 0 });
  });

  it("saves a file of a run under its own name", async () => {
    const saved: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function click(this: HTMLAnchorElement) { saved.push(this.download); });
    URL.createObjectURL = vi.fn(() => "blob:x");
    URL.revokeObjectURL = vi.fn();
    recordFetch(() => new Response("content"));
    expect(await packs.savePackFile("r", 1, "out.csv")).toEqual({ ok: true });
    expect(last().slice(0, 2)).toEqual(["GET", "/api/packs/runs/r/files/1"]);
    expect(saved).toEqual(["out.csv"]);
    recordFetch(() => jsonResponse({ detail: "gone" }, 404));
    expect((await packs.savePackFile("r", 1, "x")).ok).toBe(false);
    recordFetch(() => new Response("broken", { status: 500 }));
    expect((await packs.savePackFile("r", 1, "x")).ok).toBe(false);
    recordFetch(() => { throw new Error("offline"); });
    expect((await packs.savePackFile("r", 1, "x")).ok).toBe(false);
    vi.restoreAllMocks();
  });
});
