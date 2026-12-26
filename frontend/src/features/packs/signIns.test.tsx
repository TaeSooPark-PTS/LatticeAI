import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import * as api from "@/api/packs";
import type { Pack, SignIn } from "@/api/packs";
import { fail, ok, renderPage } from "@/test/renderPage";
import "@/i18n/packs";
import { SignIns } from "./SignIns";

const pack = { manifest: { id: "local-mail" } } as Pack;
const kept = (kept_in: string, ...sign_ins: SignIn[]) => vi.spyOn(api, "listSignIns").mockResolvedValue(ok({ sign_ins, kept_in }) as never);
const put = (label: RegExp, text: string) => fireEvent.change(screen.getByLabelText(label), { target: { value: text } });

afterEach(() => vi.restoreAllMocks());

it("keeps a password for a mail server and clears the form", async () => {
  kept("keychain");
  const keep = vi.spyOn(api, "keepSignIn").mockResolvedValue(ok({}) as never);
  renderPage(<SignIns pack={pack} />, { language: "en" });
  fireEvent.click(screen.getByRole("button", { name: "Stored sign-ins" }));
  await screen.findByText(/keychain of this computer/);
  const save = screen.getByRole("button", { name: "Save the sign-in" }) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  put(/^Name/, "work");
  put(/^User name/, "me");
  put(/^Password/, "open sesame");
  put(/^Addresses/, "imap.example.com:993\n\nsmtp.example.com:465 ");
  expect((screen.getByLabelText(/^Password/) as HTMLInputElement).type).toBe("password");
  fireEvent.click(save);
  await waitFor(() => expect(keep).toHaveBeenCalledWith("local-mail", { name: "work", kind: "password", user: "me", secret: "open sesame", addresses: ["imap.example.com:993", "smtp.example.com:465"] }));
  await waitFor(() => expect((screen.getByLabelText(/^Password/) as HTMLInputElement).value).toBe(""));
});

it("keeps a key for a web service, shows what is refused and forgets", async () => {
  kept("file", { name: "live", kind: "key", addresses: ["https://api.example.com"] });
  const keep = vi.spyOn(api, "keepSignIn").mockResolvedValueOnce(fail("Too short", {}) as never).mockResolvedValue({ ok: false, data: {} } as never);
  const forget = vi.spyOn(api, "forgetSignIn").mockResolvedValue(ok({}) as never);
  renderPage(<SignIns pack={pack} />, { language: "en" });
  fireEvent.click(screen.getByRole("button", { name: "Stored sign-ins" }));
  await screen.findByText(/only your account can read/);
  fireEvent.change(screen.getByLabelText("Sign-in kind"), { target: { value: "key" } });
  put(/^Name/, "new");
  put(/^Header name/, "x-api-key");
  put(/^Key/, "abc");
  put(/^Addresses/, "https://api.example.com");
  const save = screen.getByRole("button", { name: "Save the sign-in" });
  fireEvent.click(save);
  expect((await screen.findByRole("alert")).textContent).toBe("Too short");
  expect(keep).toHaveBeenCalledWith("local-mail", { name: "new", kind: "key", header: "x-api-key", secret: "abc", addresses: ["https://api.example.com"] });
  fireEvent.click(save);
  await waitFor(() => expect(screen.getByRole("alert").textContent).not.toBe("Too short"));
  fireEvent.click(screen.getByRole("button", { name: "Forget live" }));
  await waitFor(() => expect(forget).toHaveBeenCalledWith("local-mail", "live"));
});
