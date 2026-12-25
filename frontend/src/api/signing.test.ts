import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { latticeApi } from "./client";
import { apiJson } from "./base";
import { fromBase64Url, toBase64Url } from "./signing";
import { resumeAgentApproval } from "./streaming";
import { keyPlace, registerKey } from "./vault";
import { useAppStore } from "@/store/appStore";

const bytes = (text: string) => new TextEncoder().encode(text).buffer as ArrayBuffer;
const json = (body: unknown, status = 200) => Response.json(body, { status });
const wants = () => json({ error: "signature_required", detail: "no" }, 428);

let sent: Request[];
let used: ReturnType<typeof vi.fn>;
let made: ReturnType<typeof vi.fn>;
let keys: string[];
let options: number;
let known: string[];

beforeEach(() => {
  sent = [];
  keys = [toBase64Url(bytes("key"))];
  options = 200;
  known = [];
  useAppStore.setState({ apiBase: "http://localhost:4000", language: "en" } as never);
  vi.stubGlobal("PublicKeyCredential", function Key() {});
  vi.stubGlobal("isSecureContext", true);
  used = vi.fn(async () => ({
    id: keys[0], rawId: bytes("key"),
    getClientExtensionResults: () => ({ prf: { results: { first: bytes("secret") } } }),
    response: { clientDataJSON: bytes("said"), authenticatorData: bytes("data"), signature: bytes("signed") },
  }));
  made = vi.fn(async () => ({
    id: keys[0], rawId: bytes("key"),
    getClientExtensionResults: () => ({ prf: { enabled: true } }),
    response: { clientDataJSON: bytes("said"), attestationObject: bytes("attested") },
  }));
  vi.stubGlobal("navigator", { ...navigator, credentials: { get: used, create: made } });
  vi.stubGlobal("fetch", vi.fn(async (input: Request | string, init?: RequestInit) => {
    const request = new Request(input, init);
    sent.push(request.clone());
    if (request.url.endsWith("/signing/options")) return options === 200 ? json({ challenge: toBase64Url(bytes("ask")), rp_id: "localhost", keys }) : json({ detail: "no" }, options);
    if (request.url.endsWith("/passkeys/options")) return json({ challenge: toBase64Url(bytes("ask")), rp_id: "localhost", user_id: "dQ", user_name: "me", algorithms: [-7], known, salt: toBase64Url(bytes("salt")) });
    if (request.url.endsWith("/api/vault/passkeys")) return json({ passkeys: [], signs_risky: false });
    return request.headers.get("x-lattice-signature") ? json({ done: true }) : wants();
  }));
});
afterEach(() => { vi.unstubAllGlobals(); useAppStore.setState({ apiBase: "" } as never); });

describe("requests that a security key has to sign", () => {
  it("turns bytes into text and back", () => {
    const raw = Uint8Array.from([0, 251, 255, 62, 63]);
    expect(toBase64Url(raw)).toBe("APv_Pj8");
    expect([...fromBase64Url("APv_Pj8")]).toEqual([...raw]);
    expect(toBase64Url(new DataView(raw.buffer, 1, 2))).toBe("-_8");
  });

  it("asks the key about exactly this request and sends it again with the answer", async () => {
    const done = await latticeApi.approveProposal("one two");
    expect(done).toMatchObject({ ok: true, data: { done: true } });
    const [first, asked, again] = sent as [Request, Request, Request];
    const body = await first.arrayBuffer();
    expect(await asked.json()).toEqual({
      method: "POST",
      path: "/api/proposals/one%20two/approve",
      body_sha256: toBase64Url(await crypto.subtle.digest("SHA-256", body)),
    });
    expect(await again.text()).toBe(new TextDecoder().decode(body));
    expect(again.headers.get("content-type")).toBe(first.headers.get("content-type"));
    const header = again.headers.get("x-lattice-signature") ?? "";
    expect(JSON.parse(new TextDecoder().decode(fromBase64Url(header)))).toEqual({
      id: keys[0], client_data: toBase64Url(bytes("said")), authenticator_data: toBase64Url(bytes("data")), signature: toBase64Url(bytes("signed")),
    });
    expect(used.mock.calls[0]?.[0].publicKey).toMatchObject({ rpId: "localhost", userVerification: "required" });
  });

  it("covers the approval of an agent too, and leaves other answers alone", async () => {
    const done = await resumeAgentApproval({ run_id: "r", approval_token: "t", approve: true });
    expect(done.ok).toBe(true);
    expect(sent.map((request) => new URL(request.url).pathname)).toEqual(["/agent/resume", "/api/vault/signing/options", "/agent/resume"]);
    vi.stubGlobal("fetch", vi.fn(async () => json({ detail: "gone" }, 404)));
    expect(await apiJson("DELETE", "/api/vault/backups/x", { shape: {} })).toMatchObject({ ok: false, status: 404, error: "gone" });
    expect(used).toHaveBeenCalledTimes(1);
  });

  it("signs a request without a body and sends none", async () => {
    expect(await apiJson("DELETE", "/api/vault/backups/x", { shape: {} })).toMatchObject({ ok: true });
    const again = sent.at(-1) as Request;
    expect([again.method, again.body]).toEqual(["DELETE", null]);
    expect(again.headers.has("x-lattice-signature")).toBe(true);
  });

  it("says why nothing was done", async () => {
    const said = async () => (await latticeApi.approveProposal("p")).error;
    used.mockRejectedValueOnce(new Error("NotAllowedError"));
    expect(await said()).toContain("nothing was done");
    keys = [];
    expect(await said()).toContain("none is registered");
    options = 409;
    expect(await said()).toContain("do not work at this address");
    vi.stubGlobal("PublicKeyCredential", undefined);
    expect(await said()).toContain("this window cannot use one");
    expect(sent.some((request) => request.headers.has("x-lattice-signature"))).toBe(false);
  });
});

describe("a new security key", () => {
  it("is registered with the secret that opens the folder", async () => {
    expect(await registerKey("Desk")).toMatchObject({ ok: true });
    expect(await sent.at(-1)?.json()).toEqual({ label: "Desk", client_data: toBase64Url(bytes("said")), attestation: toBase64Url(bytes("attested")), secret: toBase64Url(bytes("secret")) });
    used.mockRejectedValueOnce(new Error("no"));
    await registerKey("Signs only");
    expect(await sent.at(-1)?.json()).not.toHaveProperty("secret");
    made.mockRejectedValueOnce(new Error("no"));
    expect(await registerKey("None")).toBeNull();
  });

  it("names the keys that are registered already", async () => {
    known = [toBase64Url(bytes("old"))];
    await registerKey("Second");
    const excluded = made.mock.calls[0]?.[0].publicKey.excludeCredentials;
    expect(excluded.map((one: { id: Uint8Array }) => new TextDecoder().decode(one.id))).toEqual(["old"]);
  });

  it("uses a secret that came at once, and none from a key that has none", async () => {
    const answers = (prf: unknown) => made.mockResolvedValueOnce({
      id: keys[0], rawId: bytes("key"), getClientExtensionResults: () => ({ prf }),
      response: { clientDataJSON: bytes("said"), attestationObject: bytes("attested") },
    });
    answers({ enabled: true, results: { first: bytes("early") } });
    await registerKey("At once");
    expect(await sent.at(-1)?.json()).toMatchObject({ secret: toBase64Url(bytes("early")) });
    answers({ enabled: false });
    await registerKey("No secret");
    expect(await sent.at(-1)?.json()).not.toHaveProperty("secret");
    expect(used).not.toHaveBeenCalled();
  });

  it("is not made when the app refuses the question", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json({ detail: "encrypt first" }, 409)));
    expect(await registerKey("Early")).toEqual(expect.objectContaining({ ok: false, status: 409, error: "encrypt first", data: { passkeys: [], signs_risky: false } }));
    expect(made).not.toHaveBeenCalled();
  });

  it("knows where keys work", async () => {
    useAppStore.setState({ apiBase: "" } as never);
    expect(await keyPlace()).toBe("here");
    useAppStore.setState({ apiBase: "http://127.0.0.1" } as never);
    expect(await keyPlace()).toEqual({ link: "http://localhost/app" });
    useAppStore.setState({ apiBase: "http://localhost:4000" } as never);
    expect(await keyPlace()).toBe("here");
    useAppStore.setState({ apiBase: "http://127.0.0.1:4000" } as never);
    expect(await keyPlace()).toEqual({ link: "http://localhost:4000/app" });
    useAppStore.setState({ apiBase: "http://192.168.0.7:4000" } as never);
    expect(await keyPlace()).toBe("unsupported");
  });
});
