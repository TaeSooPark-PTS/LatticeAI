import { act as settle, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as redacted from "@/api/redacted";
import * as vault from "@/api/vault";
import * as page from "@/test/renderPage";
import BackupsPanel from "./BackupsPanel";
import ErasePanel from "./ErasePanel";
import { hiddenRanges, placesOf } from "./hiding";
import LockPanel from "./LockPanel";
import RedactedPanel from "./RedactedPanel";
import { SafetyCards } from "./SafetyCards";

const { vaultApi } = vault;
const { redactedApi } = redacted;
const { renderPage } = page;
const ok = (data: unknown) => page.ok(data) as never;
const fail = (text: string) => page.fail(text, {}) as never;
const CODE = "ABCD-EFGH-JKMN-PQRS-TUVW-XYZ2-3456-789A";
const plain: vault.VaultOverview = {
  protected: false, pending: null, problem: null, created_at: null, keystore: null, in_hardware: false, recovery: false,
  waiting: { databases: 0, files: 0 }, not_covered: ["exports", "logs"],
};
const locked: vault.VaultOverview = { ...plain, protected: true, keystore: "software", recovery: true };
const key = { id: "k1", label: "Desk key", added_at: "2026-12-01T00:00:00Z", site: "localhost", opens_folder: true };
const backup: vault.VaultBackup = { id: "b1", kind: "manual", note: "before the move", taken_at: "2026-12-01T00:00:00Z", bytes: 2048, new_bytes: 1024, databases: 3, files: 2 };
const backups = (change: Partial<vault.VaultBackups> = {}): vault.VaultBackups => ({
  available: true, folder: "/data/backups", own_folder: true, daily: false, snapshots: [backup], stored_bytes: 4096, pieces: 3,
  running: null, last: null, waiting: null, restored: null, problem: null, ...change,
});

const press = (name: string | RegExp) => settle(async () => { fireEvent.click(screen.getByRole("button", { name })); });
const tick = (name: string | RegExp) => settle(async () => { fireEvent.click(screen.getByRole("checkbox", { name })); });
const type = (label: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const isOff = (name: string | RegExp) => (screen.getByRole("button", { name }) as HTMLButtonElement).disabled;

beforeEach(() => {
  vi.spyOn(vaultApi, "keys").mockResolvedValue(ok({ passkeys: [], signs_risky: false }));
  vi.spyOn(vault, "keyPlace").mockResolvedValue("here");
});
afterEach(() => vi.restoreAllMocks());

describe("the cards", () => {
  it("ask for nothing before one is opened", async () => {
    const asked = vi.spyOn(vaultApi, "overview").mockResolvedValue(ok(plain));
    renderPage(<SafetyCards />, { language: "ko" });
    expect(asked).not.toHaveBeenCalled();
    await press("데이터 잠금과 보안 키: 관리");
    expect(await screen.findByText("암호화되어 있지 않습니다.")).toBeTruthy();
    await press("데이터 잠금과 보안 키: 닫기");
    expect(screen.queryByText("암호화되어 있지 않습니다.")).toBeNull();
  });
});

describe("the data lock", () => {
  const show = async (seen: vault.VaultOverview, language: "en" | "ko" = "en") => {
    const overview = vi.spyOn(vaultApi, "overview").mockResolvedValue(ok(seen));
    renderPage(<LockPanel />, { language });
    await screen.findByText(language === "en" ? "What is not encrypted" : "암호화하지 않는 것");
    return overview;
  };

  it("shows the recovery code once, until it is written down", async () => {
    const overview = await show(plain);
    expect(screen.queryByText("Security keys")).toBeNull();
    const protect = vi.spyOn(vaultApi, "protect").mockResolvedValue(ok({ ...locked, recovery_code: CODE }));
    overview.mockResolvedValue(ok({ ...locked, pending: "protect", waiting: { databases: 2, files: 5 } }));
    await press("Turn encryption on");
    expect(protect).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(CODE)).toBeTruthy();
    expect(await screen.findByText(/Files not encrypted yet: 7/)).toBeTruthy();
    expect(isOff("Close the code")).toBe(true);
    await tick(/written it down/);
    await press("Close the code");
    expect(screen.queryByText(CODE)).toBeNull();
  });

  it("warns before a key is replaced or the encryption ends, and tells what failed", async () => {
    await show(locked, "ko");
    expect(screen.getByText(/폴더 전체를 복사할 수 있는 사람은 막지 못합니다/)).toBeTruthy();
    const change = vi.spyOn(vaultApi, "changeKey").mockResolvedValue(fail("busy"));
    await press("데이터 키 바꾸기");
    expect(change).not.toHaveBeenCalled();
    await press("취소");
    await press("데이터 키 바꾸기");
    await press("데이터 키 바꾸기");
    expect(change).toHaveBeenCalledTimes(1);
    expect((await screen.findByRole("alert")).textContent).toContain("busy");
    const remove = vi.spyOn(vaultApi, "remove").mockResolvedValue(ok(locked));
    await press("암호화 끄기");
    await press("암호화 끄기");
    expect(remove).toHaveBeenCalledTimes(1);
  });

  it("offers to stay encrypted while the end of it waits", async () => {
    await show({ ...locked, pending: "remove", problem: "disk full" });
    expect(screen.getByRole("alert").textContent).toContain("disk full");
    expect(screen.queryByRole("button", { name: "Change the data key" })).toBeNull();
    const protect = vi.spyOn(vaultApi, "protect").mockResolvedValue(ok(locked));
    await press("Stay encrypted");
    expect(protect).toHaveBeenCalledTimes(1);
  });

  it("adds, lists and removes security keys, and asks for signatures", async () => {
    const listed = vi.mocked(vaultApi.keys).mockResolvedValue(ok({ passkeys: [key], signs_risky: true }));
    await show(locked);
    expect(await screen.findByText(/opens the folder and signs/)).toBeTruthy();
    const add = vi.spyOn(vault, "registerKey").mockResolvedValue(null);
    await waitFor(() => expect(isOff("Add a security key")).toBe(true));
    type("Name of the key", " Spare ");
    await press("Add a security key");
    expect(add).toHaveBeenCalledWith("Spare");
    expect((await screen.findByRole("alert")).textContent).toContain("No security key was made");
    const remove = vi.spyOn(vaultApi, "removeKey").mockResolvedValue(ok({ passkeys: [], signs_risky: false }));
    await press("Remove security key: Desk key");
    await press("Remove");
    expect(remove).toHaveBeenCalledWith("k1");
    const signing = vi.spyOn(vaultApi, "signing").mockResolvedValue(ok({ passkeys: [], signs_risky: false }));
    type("Recovery code", CODE);
    listed.mockResolvedValue(ok({ passkeys: [], signs_risky: false }));
    await press("Turn off with the recovery code");
    expect(signing).toHaveBeenCalledWith(false, CODE);
    await waitFor(() => expect((screen.getByRole("checkbox", { name: /every risky action/ }) as HTMLInputElement).disabled).toBe(true));
  });

  it("says when the time to register a key is over, and registers at the next try", async () => {
    await show(locked, "ko");
    const add = vi.spyOn(vault, "registerKey").mockResolvedValue({ ...page.fail("the time is over", {}), status: 410 } as never);
    await screen.findByLabelText("키 이름");
    type("키 이름", "지문");
    await press("보안 키 추가");
    const alert = (await screen.findByRole("alert")).textContent;
    expect(alert).toContain("등록 시간 2분이 지났습니다");
    expect(alert).not.toContain("the time is over");
    expect((screen.getByLabelText("키 이름") as HTMLInputElement).value).toBe("지문");
    add.mockResolvedValue(ok({ passkeys: [key], signs_risky: false }));
    await press("보안 키 추가");
    await waitFor(() => expect((screen.getByLabelText("키 이름") as HTMLInputElement).value).toBe(""));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("points to an address where keys work", async () => {
    vi.mocked(vault.keyPlace).mockResolvedValue({ link: "http://localhost:4000/app" });
    await show(locked);
    expect((await screen.findByRole("link")).getAttribute("href")).toBe("http://localhost:4000/app");
    expect(screen.queryByRole("button", { name: "Add a security key" })).toBeNull();
  });
});

describe("backups", () => {
  const show = async (seen: vault.VaultBackups) => {
    vi.spyOn(vaultApi, "backups").mockResolvedValue(ok(seen));
    renderPage(<BackupsPanel />, { language: "en" });
  };

  it("needs the encryption", async () => {
    await show(backups({ available: false }));
    expect(await screen.findByText(/Turn encryption on first/)).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("takes one, deletes one, and goes back only after the warning", async () => {
    await show(backups());
    await screen.findByText(/before the move/);
    const take = vi.spyOn(vaultApi, "takeBackup").mockResolvedValue(ok(backups()));
    type("Note (optional)", "today");
    await press("Back up now");
    expect(take).toHaveBeenCalledWith("today");
    const restore = vi.spyOn(vaultApi, "restore").mockResolvedValue(ok(backups()));
    await press(/^Go back to Dec/);
    expect(screen.getByText(/deleted there too/)).toBeTruthy();
    expect(restore).not.toHaveBeenCalled();
    await press("Go back to this");
    expect(restore).toHaveBeenCalledWith({ snapshot: "b1" });
    const forget = vi.spyOn(vaultApi, "deleteBackup").mockResolvedValue(ok(backups()));
    await press(/^Delete the backup/);
    await press("Delete");
    expect(forget).toHaveBeenCalledWith("b1");
  });

  it("sets the folder and the daily backup", async () => {
    await show(backups());
    const set = vi.spyOn(vaultApi, "setBackups").mockResolvedValue(ok(backups()));
    await screen.findByText("Where and when");
    type(/Whole path of the folder \(/, "/disk");
    await press("Save");
    expect(set).toHaveBeenCalledWith({ folder: "/disk" });
    await tick("Back up once a day");
    expect(set).toHaveBeenLastCalledWith({ daily: true });
  });

  it("shows work, damage and a restore that waits", async () => {
    await show(backups({
      waiting: { snapshot: "b1", taken_at: backup.taken_at, bytes: 1 }, problem: "disk away",
      last: { work: "check", at: backup.taken_at, problem: null, new_bytes: null, checked: { whole: false, snapshots: 2, pieces: 9, damaged_pieces: 1, damaged_snapshots: ["b1"] } },
      restored: { snapshot: "b0", taken_at: backup.taken_at, at: backup.taken_at, safety: "b9" },
    }));
    expect(await screen.findByText(/Damaged backups: 1/)).toBeTruthy();
    expect(screen.getByText(/disk away/)).toBeTruthy();
    expect(screen.getByText(/is in the list as a backup/)).toBeTruthy();
    expect(isOff("Back up now")).toBe(true);
    const off = vi.spyOn(vaultApi, "callOffRestore").mockResolvedValue(ok(backups()));
    await press("Do not go back");
    expect(off).toHaveBeenCalledTimes(1);
  });

  it("shows how far the work is", async () => {
    await show(backups({ running: { work: "backup", done: 3, total: 10 } }));
    const bar = (await screen.findByRole("progressbar", { name: "Backing up." })) as HTMLProgressElement;
    expect([bar.value, bar.max]).toEqual([3, 10]);
  });

  it("goes back to a backup from another folder with its code", async () => {
    await show(backups({ snapshots: [] }));
    await screen.findByText("There are no backups yet.");
    const look = vi.spyOn(vaultApi, "lookInto").mockResolvedValue(ok({ snapshots: [backup] }));
    type("Whole path of the folder with the backups", "/old");
    type("Recovery code of those backups", CODE);
    await press("Find backups");
    expect(look).toHaveBeenCalledWith("/old", CODE);
    const restore = vi.spyOn(vaultApi, "restore").mockResolvedValue(ok(backups()));
    await press(/^Go back to Dec/);
    await press("Go back to this");
    expect(restore).toHaveBeenCalledWith({ snapshot: "b1", folder: "/old", code: CODE });
  });
});

describe("erasing a workspace", () => {
  it("waits for the name, then shows the new recovery code and what is left", async () => {
    const seen = { available: true, workspaces: [{ id: "w1", name: "Client A" }], erasures: [] };
    const listed = vi.spyOn(vaultApi, "erasures").mockResolvedValue(ok(seen));
    renderPage(<ErasePanel />, { language: "en" });
    fireEvent.change(await screen.findByLabelText("Workspace to erase"), { target: { value: "w1" } });
    expect(isOff("Erase for good")).toBe(true);
    await tick(/Also delete every backup/);
    type(/Type "Client A"/, "Client A");
    const erase = vi.spyOn(vaultApi, "erase").mockResolvedValue(ok({ ...locked, recovery_code: CODE, erase: seen }));
    listed.mockResolvedValue(ok({ available: true, workspaces: [], erasures: [{ workspace_id: "w1", asked_at: backup.taken_at, finished_at: null, state: "copies_remain", copies: 2, problem: null, out_of_reach: ["/disk"] }] }));
    await press("Erase for good");
    expect(erase).toHaveBeenCalledWith({ workspace_id: "w1", remove_copies: true });
    expect(await screen.findByText(CODE)).toBeTruthy();
    expect(await screen.findByText(/still hold this workspace: 2/)).toBeTruthy();
    expect(screen.getByText(/could not be reached: \/disk/)).toBeTruthy();
  });

  it("says when it cannot be used", async () => {
    vi.spyOn(vaultApi, "erasures").mockResolvedValue(ok({ available: false, workspaces: [], erasures: [] }));
    renderPage(<ErasePanel />, { language: "ko" });
    expect(await screen.findByText(/암호화를 켠 상태에서만/)).toBeTruthy();
  });
});

describe("sharing with parts hidden", () => {
  const found = { title: "Contract", source_sha256: "ab", root: "r1", pieces: ["Call", " ", "Kim", " ", "010", "-", "1234", ".", " ", "kim"], suggested: [{ from: 4, to: 7, kind: "phone" }] };

  it("counts the places of words and joins them", () => {
    expect(placesOf(found.pieces, "kim")).toEqual([2, 9]);
    expect(placesOf(found.pieces, "l kim 0")).toEqual([0, 1, 2, 3, 4]);
    expect(placesOf(found.pieces, "  ")).toEqual([]);
    expect(placesOf(["aa", "a"], "a")).toEqual([0, 1]);
    expect(hiddenRanges(new Set([9, 4, 6, 5]))).toEqual([[4, 7], [9, 10]]);
  });

  it("hides what is pressed, suggested and searched, and saves the file", async () => {
    vi.spyOn(redactedApi, "documents").mockResolvedValue(ok({ documents: [{ id: "d1", filename: "contract.md" }] }));
    vi.spyOn(redactedApi, "read").mockResolvedValue(ok(found));
    const make = vi.spyOn(redactedApi, "make").mockResolvedValue(ok({ signer: { fingerprint: "aa:bb" } }));
    const save = vi.spyOn(redacted, "saveAsFile").mockReturnValue();
    renderPage(<RedactedPanel />, { language: "en" });
    await screen.findByRole("option", { name: "contract.md" });
    await settle(async () => { fireEvent.change(screen.getByLabelText("Document to share"), { target: { value: "d1" } }); });
    expect(isOff("Make the file")).toBe(true);
    await press("Phone: 010-1234");
    type(/Hide every place/, "KIM");
    await press("Hide");
    const text = within(screen.getByRole("group", { name: "Text of the document" }));
    const pressed = () => text.getAllByRole("button", { pressed: true }).map((button) => button.textContent);
    expect(pressed()).toEqual(["Kim", "010", "-", "1234", "kim"]);
    fireEvent.click(text.getByRole("button", { name: "kim" }));
    fireEvent.click(text.getByRole("button", { name: "Call" }));
    fireEvent.click(text.getByRole("button", { name: "Kim" }), { shiftKey: true });
    expect(pressed()).toEqual(["010", "-", "1234"]);
    await tick("Hide the title too");
    await press("Make the file");
    expect(make).toHaveBeenCalledWith({ document_id: "d1", workspace_id: "personal", root: "r1", hide: [[4, 7]], hide_title: true, show_source: false });
    expect(save).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/aa:bb/)).toBeTruthy();
  });

  it("checks a file that came from somebody", async () => {
    vi.spyOn(redactedApi, "documents").mockResolvedValue(ok({ documents: [] }));
    const check = vi.spyOn(redactedApi, "check");
    renderPage(<RedactedPanel />, { language: "en" });
    const give = async (text: string) => settle(async () => { fireEvent.change(await screen.findByLabelText(/Choose a file with parts hidden/), { target: { files: [new File([text], "a.json")] } }); });
    await give("no");
    expect((await screen.findByRole("alert")).textContent).toContain("not a document");
    expect(check).not.toHaveBeenCalled();
    check.mockResolvedValue(ok({ problem: "altered", checked: null }));
    await give("{}");
    expect((await screen.findByRole("alert")).textContent).toContain("Do not rely on it");
    check.mockResolvedValue(ok({ problem: null, checked: { fingerprint: "cc", from: "unknown", made_at: backup.taken_at, title: null, source_sha256: null, parts: [{ text: "Call " }, { hidden: 3 }], visible: 2, hidden: 3, gaps: 1 } }));
    await give("{}");
    expect(await screen.findByText(/^The visible text is unchanged/)).toBeTruthy();
    expect(screen.getByText("hidden 3")).toBeTruthy();
    expect(screen.getByText("(title hidden)")).toBeTruthy();
    expect(screen.getByText(/does not say that the text is true/)).toBeTruthy();
  });
});
