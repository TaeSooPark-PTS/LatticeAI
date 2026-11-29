import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { expect, it, vi } from "vitest";
import { latticeApi } from "@/api/client";
import { ok, stubApi } from "@/test/renderPage";
import { useSettingsPanel } from "./useSystemPanels";

it("serializes archive import and invalidates only successful apply operations", async () => {
  let complete!: (value: unknown) => void;
  stubApi({ brainArchiveImport: () => new Promise((resolve) => { complete = resolve; }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const invalidate = vi.spyOn(qc, "invalidateQueries");
  const { result } = renderHook(useSettingsPanel, {
    wrapper: ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
  });

  const submit = result.current.archiveImport.submit;
  await act(async () => {
    const active = submit("/tmp/brain", "pass", "merge", true);
    expect(await submit("/tmp/brain", "pass", "merge", false)).toBeUndefined();
    complete(ok({}));
    await active;
  });
  expect(latticeApi.brainArchiveImport).toHaveBeenCalledOnce();
  expect(invalidate).not.toHaveBeenCalled();

  await act(async () => {
    const active = submit("/tmp/brain", "pass", "merge", false);
    complete(ok({}));
    await active;
  });
  expect(invalidate).toHaveBeenCalledWith({ queryKey: ["brainStorage"] });
  expect(result.current.archiveImport.pending).toBe(false);
});
