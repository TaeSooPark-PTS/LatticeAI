import { beforeEach, expect, it, vi } from "vitest";
import { dispatcherCalls, jsonResponse, recordFetch } from "@/test/apiClientHarness";
import { redactedApi, saveAsFile } from "./redacted";
import { referencesApi, type StaleCopy } from "./references";
import { vaultApi } from "./vault";

type Sent = [Promise<unknown>, string, string, unknown];

const sendsEach = async (calls: Sent[]) => {
  await Promise.all(calls.map(([call]) => call));
  const sent = dispatcherCalls.map((call) => [call.method, `${call.url.pathname}${call.url.search}`, call.body]);
  expect(sent).toHaveLength(calls.length);
  for (const [, method, path, body] of calls) expect(sent).toContainEqual([method, path, body]);
};

beforeEach(() => { recordFetch(() => jsonResponse({})); });

it("sends each request about the data lock to its route", async () => {
  const erase = { workspace_id: "w", remove_copies: true };
  await sendsEach([
    [vaultApi.overview(), "GET", "/api/vault", undefined],
    [vaultApi.protect(), "POST", "/api/vault/protect", {}],
    [vaultApi.newCode(), "POST", "/api/vault/recovery-code", {}],
    [vaultApi.changeKey(), "POST", "/api/vault/change-key", {}],
    [vaultApi.remove(), "POST", "/api/vault/remove", {}],
    [vaultApi.keys(), "GET", "/api/vault/passkeys", undefined],
    [vaultApi.removeKey("a/b"), "DELETE", "/api/vault/passkeys/a%2Fb", undefined],
    [vaultApi.signing(false, "CODE"), "PUT", "/api/vault/signing", { signs_risky: false, recovery_code: "CODE" }],
    [vaultApi.backups(), "GET", "/api/vault/backups", undefined],
    [vaultApi.setBackups({ daily: true }), "PUT", "/api/vault/backups", { daily: true }],
    [vaultApi.takeBackup("note"), "POST", "/api/vault/backups", { note: "note" }],
    [vaultApi.checkBackups(), "POST", "/api/vault/backups/check", {}],
    [vaultApi.lookInto("/old", "CODE"), "POST", "/api/vault/backups/open", { folder: "/old", code: "CODE" }],
    [vaultApi.deleteBackup("b/1"), "DELETE", "/api/vault/backups/b%2F1", undefined],
    [vaultApi.restore({ snapshot: "b" }), "POST", "/api/vault/restore", { snapshot: "b" }],
    [vaultApi.callOffRestore(), "DELETE", "/api/vault/restore", undefined],
    [vaultApi.erasures(), "GET", "/api/vault/erase", undefined],
    [vaultApi.erase(erase), "POST", "/api/vault/erase", erase],
  ]);
});

it("sends each request about shared documents and stale copies to its route", async () => {
  const making = { document_id: "d", workspace_id: "w", root: "r", hide: [[0, 2]], hide_title: false, show_source: true };
  const copy: StaleCopy = { workspace: "w", derived_kind: "file", derived_id: "a.pptx", derived_title: "A", place: "1", source_id: "n", source_title: null, state: "changed" };
  await sendsEach([
    [redactedApi.documents(), "GET", "/knowledge-graph/documents?limit=200", undefined],
    [redactedApi.read("d", "w"), "POST", "/api/knowledge-graph/redacted/read", { document_id: "d", workspace_id: "w" }],
    [redactedApi.make(making), "POST", "/api/knowledge-graph/redacted/make", making],
    [redactedApi.check({ a: 1 }), "POST", "/api/knowledge-graph/redacted/check", { share: { a: 1 } }],
    [referencesApi.stale(null), "GET", "/knowledge-graph/references/stale", undefined],
    [referencesApi.stale(7, new AbortController().signal), "GET", "/knowledge-graph/references/stale?after=7", undefined],
    [referencesApi.keep(copy, 7), "POST", "/knowledge-graph/references/keep", { kind: "file", document_id: "a.pptx", source_id: "n", version: 7 }],
    [referencesApi.forget(copy), "POST", "/knowledge-graph/references/forget", { kind: "file", document_id: "a.pptx" }],
  ]);
});

it("saves a shared document under its name and leaves nothing behind", async () => {
  const saved: Array<[string, string]> = [];
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function click(this: HTMLAnchorElement) { saved.push([this.download, this.href]); });
  const made = vi.fn((_blob: Blob) => "blob:share");
  URL.createObjectURL = made as never;
  URL.revokeObjectURL = vi.fn();
  saveAsFile("share.json", { title: "Contract" });
  expect(saved).toEqual([["share.json", "blob:share"]]);
  expect(await made.mock.calls[0]![0].text()).toBe('{"title":"Contract"}');
  expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:share");
  expect(document.querySelector("a[download]")).toBeNull();
  click.mockRestore();
});
