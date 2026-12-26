import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "@/store/appStore";
import { deviceProblem, devicesApi, writePack } from "./devices";

const answer = (body: unknown, status = 200) => new Response(typeof body === "string" ? body : JSON.stringify(body), { status, statusText: "Broken" });
let fetched: ReturnType<typeof vi.fn>;

beforeEach(() => {
  useAppStore.setState({ language: "en", apiBase: "http://host" } as never);
  fetched = vi.fn(async () => answer({ ok: true }));
  vi.stubGlobal("fetch", fetched);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  useAppStore.setState({ apiBase: "" } as never);
});

describe("devices over HTTP", () => {
  it("calls every route the host has", async () => {
    const file = new File(["x"], "a.latticepack");
    await devicesApi.overview();
    await devicesApi.settings({ enabled: true });
    await devicesApi.sync();
    await devicesApi.showCode();
    await devicesApi.endPairing();
    await devicesApi.enterCode("c");
    await devicesApi.confirm("123456");
    await devicesApi.revoke("p");
    await devicesApi.makeRelay("p", "https://r");
    await devicesApi.joinRelay("p", "i");
    await devicesApi.dropRelay("p");
    await devicesApi.share("p", "", {});
    await devicesApi.choose("s", {});
    await devicesApi.leave("s");
    await devicesApi.accept("s");
    await devicesApi.decline("s");
    await devicesApi.conflicts("s");
    await devicesApi.keep("s", "d", "b");
    await devicesApi.files("s");
    await devicesApi.fetchFile("s", "n");
    await devicesApi.moveRun("s", "r", "p");
    await devicesApi.readPack(file);
    expect(fetched.mock.calls.map(([url, init]) => `${init.method} ${url.slice("http://host/api/devices".length)}`)).toEqual([
      "GET ", "PUT /settings", "POST /sync", "POST /pairing", "DELETE /pairing", "POST /pairing/join", "POST /pairing/confirm",
      "DELETE /peers/p", "PUT /peers/p/relay", "PUT /peers/p/relay", "DELETE /peers/p/relay",
      "POST /shares", "PUT /shares/s", "DELETE /shares/s", "POST /shares/s/accept", "POST /shares/s/decline", "GET /shares/s/conflicts",
      "POST /shares/s/conflicts/d", "GET /shares/s/files", "POST /shares/s/files", "POST /shares/s/runs", "POST /pack",
    ]);
    expect(fetched.mock.calls[1]![1].body).toBe('{"enabled":true}');
    expect(fetched.mock.calls.at(-1)![1].body).toBe(file);
  });

  it("explains a refusal in the language of the person", async () => {
    fetched.mockResolvedValueOnce(answer({ code: "unreachable", detail: "x" }, 502));
    expect((await devicesApi.sync()).error).toBe("The other device did not answer.");
    fetched.mockResolvedValueOnce(answer({ detail: "x" }, 403));
    expect((await devicesApi.sync()).error).toBe("Only an administrator can manage devices.");
    fetched.mockResolvedValueOnce(answer("no json", 500));
    expect((await devicesApi.sync()).error).toBe("Broken");
    fetched.mockRejectedValueOnce(new Error("Failed to fetch"));
    expect((await devicesApi.sync()).ok).toBe(false);
    expect(deviceProblem(null)).toBeNull();
  });

  it("saves an exchange file under the name of the workspace", async () => {
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: vi.fn(() => "blob:x"), revokeObjectURL: vi.fn() }));
    const names: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) { names.push(this.download); });
    fetched.mockResolvedValueOnce(answer("bytes"));
    expect((await writePack("s", "Home", true)).ok).toBe(true);
    expect(fetched.mock.calls[0]![0]).toBe("http://host/api/devices/shares/s/pack?everything=true");
    expect(names).toEqual(["Home.latticepack"]);
    fetched.mockResolvedValueOnce(answer({ code: "off" }, 409));
    expect((await writePack("s", "Home", false)).error).toMatch(/are off/);
    fetched.mockRejectedValueOnce(new Error("gone"));
    expect((await writePack("s", "Home", false)).error).toBe("gone");
  });
});
