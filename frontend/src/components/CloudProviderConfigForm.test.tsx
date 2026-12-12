import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import { latticeApi, type CloudProviderStatus } from "@/api/client";
import { CloudProviderConfigForm } from "./CloudProviderConfigForm";

function renderForm(status: CloudProviderStatus, language: "ko" | "en" = "en") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <CloudProviderConfigForm language={language} status={status} />
    </QueryClientProvider>,
  );
}

describe("CloudProviderConfigForm", () => {
  beforeEach(() => vi.restoreAllMocks());

  it("saves and verifies a new provider API key and handles presets", async () => {
    const saveSpy = vi.spyOn(latticeApi, "configureCloudProvider").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: { configured: true, mode: "api_key", provider: "openrouter", model: "openai/gpt-4o-mini" },
    } as never);

    renderForm({ configured: false, mode: "none", provider: "", model: "", detail: null });

    expect(screen.getByTestId("cloud-config-save").hasAttribute("disabled")).toBe(true);
    fireEvent.change(screen.getByTestId("cloud-config-provider"), { target: { value: "openrouter" } });
    fireEvent.change(screen.getByTestId("cloud-config-api-key"), { target: { value: "sk-or-test" } });
    fireEvent.change(screen.getByTestId("cloud-config-model"), { target: { value: "openai/gpt-4o" } });
    fireEvent.change(screen.getByTestId("cloud-config-base-url"), { target: { value: "https://alt.openrouter.ai/api/v1" } });

    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(saveSpy).toHaveBeenCalledWith({
      mode: "api_key",
      provider: "openrouter",
      api_key: "sk-or-test",
      base_url: "https://alt.openrouter.ai/api/v1",
      model: "openai/gpt-4o",
    }));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toContain("saved and verified"));

    fireEvent.change(screen.getByTestId("cloud-config-provider"), { target: { value: "custom" } });
    expect((screen.getByTestId("cloud-config-base-url") as HTMLInputElement).value).toBe("");
  });

  it("reports unverified saves, errors, and clears an existing configuration", async () => {
    const saveSpy = vi.spyOn(latticeApi, "configureCloudProvider")
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { configured: false, mode: "api_key", provider: "openai", model: "gpt-4o-mini", detail: "401 unauthorized" },
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { configured: false, mode: "api_key", provider: "openai", model: "gpt-4o-mini", detail: null },
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 400,
        source: "unavailable",
        error: "invalid url",
        data: { configured: false, mode: "none", provider: "", model: "" },
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 500,
        source: "unavailable",
        data: { configured: false, mode: "none", provider: "", model: "" },
      } as never);

    const clearSpy = vi.spyOn(latticeApi, "clearCloudProvider")
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { configured: false, mode: "none", provider: "", model: "" },
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 500,
        source: "unavailable",
        error: "disk full",
        data: { configured: false, mode: "none", provider: "", model: "" },
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 500,
        source: "unavailable",
        data: { configured: false, mode: "none", provider: "", model: "" },
      } as never);

    renderForm({ configured: true, mode: "api_key", provider: "openai", model: "gpt-4o-mini", detail: "10 models" });
    fireEvent.change(screen.getByTestId("cloud-config-provider"), { target: { value: "unknown" } });
    fireEvent.change(screen.getByTestId("cloud-config-model"), { target: { value: "" } });

    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toBe("401 unauthorized"));

    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toContain("verification failed"));

    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toBe("invalid url"));

    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(4));

    await userEvent.click(screen.getByTestId("cloud-config-clear"));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toContain("cleared"));

    await userEvent.click(screen.getByTestId("cloud-config-clear"));
    await waitFor(() => expect(screen.getByTestId("cloud-config-feedback").textContent).toBe("disk full"));

    await userEvent.click(screen.getByTestId("cloud-config-clear"));
    await waitFor(() => expect(clearSpy).toHaveBeenCalledTimes(3));
  });

  it.each(["0600", null])("reports file permissions %s and a failed key save", async (permissions) => {
    vi.spyOn(latticeApi, "configureCloudProvider").mockResolvedValue({ ok: false, error: "locked" } as never);
    renderForm({
      configured: true, mode: "api_key", provider: "openai", model: "local", detail: null,
      key_storage: { location: "file", keychain_available: true, file_permissions: permissions,
        cleanup: { state: "clean", pending: 0, last_error: null } },
    });
    expect(screen.getByTestId("cloud-config-storage").textContent).toContain(permissions ?? "?");
    fireEvent.change(screen.getByTestId("cloud-config-api-key"), { target: { value: "test-key" } });
    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await screen.findByText("locked");
    expect(screen.getByTestId("cloud-config-file-fallback")).toBeTruthy();
  });

  it("only sends the file fallback after the user opts in when the keychain is unavailable", async () => {
    const saveSpy = vi.spyOn(latticeApi, "configureCloudProvider").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: { configured: true, mode: "api_key", provider: "openai", model: "gpt-4o-mini" },
    } as never);
    renderForm({
      configured: false,
      mode: "none",
      provider: "",
      model: "",
      detail: null,
      key_storage: {
        location: "none",
        keychain_available: false,
        file_permissions: null,
        cleanup: { state: "pending", pending: 1, last_error: null },
      },
    });
    expect(screen.getByTestId("cloud-config-storage").textContent).toContain("No key stored");
    expect(screen.getByTestId("cloud-config-cleanup-pending").textContent).toContain("1 old key");
    expect(screen.getByTestId("cloud-config-clear")).toBeTruthy();
    fireEvent.change(screen.getByTestId("cloud-config-api-key"), { target: { value: "sk-file" } });
    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(1));
    expect(saveSpy.mock.calls[0]![0]).not.toHaveProperty("allow_file_fallback");

    fireEvent.change(screen.getByTestId("cloud-config-api-key"), { target: { value: "sk-file" } });
    await userEvent.click(screen.getByTestId("cloud-config-file-fallback"));
    await userEvent.click(screen.getByTestId("cloud-config-save"));
    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(2));
    expect(saveSpy.mock.calls[1]![0]).toMatchObject({ allow_file_fallback: true, api_key: "sk-file" });
  });
});
