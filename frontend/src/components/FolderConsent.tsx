import { useCallback, useEffect, useRef, useState } from "react";
import { latticeApi } from "@/api/client";
import { refused } from "@/api/folder";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { Button } from "./ui/button";

type Consent = { path: string; decide: (allowed: boolean) => void };

export function useFolderConsent() {
  const [consent, setConsent] = useState<Consent | null>(null);
  const active = useRef<AbortController | null>(null);
  const workspaceId = useAppStore(state => state.workspaceId);

  useEffect(() => () => active.current?.abort(), [workspaceId]);

  const requestFolder = useCallback(async (path: string) => {
    active.current?.abort();
    const controller = new AbortController();
    active.current = controller;
    const { language } = useAppStore.getState();
    const cancelled = () => refused(t(language, "shell.folder.cancelled"));
    const probe = await latticeApi.connectFolder(path);
    if (controller.signal.aborted || workspaceId !== useAppStore.getState().workspaceId) return cancelled();
    if (!probe.ok) return probe;
    const token = probe.data.approval_token;
    if (typeof token !== "string" || !token.trim()) return refused(t(language, "shell.folder.invalid"));
    const allowed = await new Promise<boolean>(resolve => {
      const decide = (value: boolean) => {
        setConsent(current => current?.decide === decide ? null : current);
        resolve(value);
      };
      controller.signal.addEventListener("abort", () => decide(false), { once: true });
      setConsent({ path, decide });
    });
    if (!allowed || controller.signal.aborted) return cancelled();
    return latticeApi.approveFolder({ path, token, workspaceId });
  }, [workspaceId]);

  return { consent, requestFolder };
}

export function FolderConsent({ consent }: { consent: Consent | null }) {
  const language = useAppStore(state => state.language);
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = dialog.current;
    if (!element || !consent) return;
    if (element.showModal) element.showModal();
    else element.open = true;
    return () => element.close?.();
  }, [consent]);
  if (!consent) return null;
  const message = t(language, "shell.folder.allow", { path: consent.path });
  return (
    <dialog ref={dialog} aria-label={message} onCancel={() => consent.decide(false)}
      className="m-auto w-[min(28rem,90vw)] rounded-xl border bg-background p-6 text-foreground shadow-xl backdrop:bg-black/50">
      <p className="whitespace-pre-wrap break-words text-sm">{message}</p>
      <div className="mt-5 flex justify-end gap-2">
        <Button type="button" variant="outline" onClick={() => consent.decide(false)}>{t(language, "capture.import.cancel")}</Button>
        <Button type="button" onClick={() => consent.decide(true)}>{t(language, "shell.folder.approve")}</Button>
      </div>
    </dialog>
  );
}
