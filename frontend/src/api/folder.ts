import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { post, type ApiResult } from "./base";

const endpoint = "/knowledge-graph/local/index";

export type FolderGrant = { path: string; token: string; workspaceId: string | null };

export function refused(error: string, status = 0): ApiResult<Record<string, unknown>> {
  return { ok: false, status, data: {}, error, source: "unavailable" };
}

export async function connectFolder(path: string) {
  const { language, workspaceId } = useAppStore.getState();
  const probe = await post<Record<string, unknown>>(endpoint, { path, approved: false }, {});
  if (!probe.ok) return probe;
  const token = probe.data?.approval_token;
  if (typeof token !== "string" || !token.trim()) return refused(t(language, "shell.folder.invalid"));
  if (workspaceId !== useAppStore.getState().workspaceId) return refused(t(language, "shell.folder.cancelled"));
  return probe;
}

export async function approveFolder({ path, token, workspaceId }: FolderGrant) {
  const { language } = useAppStore.getState();
  const changed = () => workspaceId !== useAppStore.getState().workspaceId;
  if (changed() || !token.trim()) return refused(t(language, "shell.folder.cancelled"));
  const approval = await post<Record<string, unknown>>(`/permissions/approve/${encodeURIComponent(token)}`, {}, {});
  if (approval.status === 403) return refused(t(language, "shell.folder.admin"), 403);
  if (!approval.ok) return approval;
  if (approval.data?.ok !== true) return refused(t(language, "shell.folder.invalid"));
  if (changed()) return refused(t(language, "shell.folder.cancelled"));
  return post(endpoint, {
    path, approved: true, approval_token: token, watch_enabled: true,
    consent: { approved: true, source: "desktop-spa" },
  }, {});
}
