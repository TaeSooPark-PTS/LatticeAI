import { useMutation, useQuery } from "@tanstack/react-query";

import { latticeApi } from "@/api/client";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { useConversationSession } from "./conversationSession";
import { navigateHash } from "./navigation";

function scrollToBoundaryPanel(attempt = 0) {
  const panel = document.getElementById("network-boundary-panel");
  if (panel) {
    panel.scrollIntoView({ behavior: "smooth", block: "start" });
    return;
  }
  if (attempt < 8) window.setTimeout(() => scrollToBoundaryPanel(attempt + 1), 50);
}

export function openNetworkBoundaryPanel() {
  navigateHash("/settings");
  scrollToBoundaryPanel();
}

export function CloudBoundaryHint({ language, draft = "" }: { language: Language; draft?: string }) {
  const preferLocalOnly = useConversationSession((state) => state.preferLocalOnly);
  const setPreferLocalOnly = useConversationSession((state) => state.setPreferLocalOnly);
  const workspaceId = useAppStore((state) => state.workspaceId);
  const preview = useMutation({
    mutationFn: ({ message }: { message: string; workspace: string | null }) => latticeApi.previewCloudContext(message),
  });
  const boundary = useQuery({
    queryKey: ["networkBoundary", workspaceId],
    queryFn: latticeApi.networkBoundary,
  });
  const allowsCloud = Boolean(boundary.data?.ok && boundary.data.data.allows_cloud);
  if (!allowsCloud) return null;

  return (
    <div className="brain-cloud-hint" data-testid="cloud-boundary-hint">
      <button
        type="button"
        className="brain-cloud-hint-link"
        data-testid="cloud-boundary-allowed"
        aria-label={t(language, "brain.cloud.allowed.aria")}
        onClick={openNetworkBoundaryPanel}
      >
        {t(language, "brain.cloud.allowed")}
      </button>
      {draft.trim() && !preferLocalOnly ? (
        <div>
          <button type="button" disabled={preview.isPending}
            onClick={() => preview.mutate({ message: draft, workspace: workspaceId })}>
            {t(language, "brain.cloud.preview")}
          </button>
          {preview.variables?.message === draft && preview.variables.workspace === workspaceId && !preview.isPending ? (
            <p role="status">{preview.data?.ok && preview.data.data.allows_cloud
              ? preview.data.data.would_block || preview.data.data.compact_preview
              : t(language, "brain.cloud.previewUnavailable")}</p>
          ) : null}
        </div>
      ) : null}
      <label className="brain-cloud-hint-toggle">
        <input
          type="checkbox"
          data-testid="cloud-local-only-toggle"
          checked={preferLocalOnly}
          onChange={(event) => setPreferLocalOnly(event.target.checked)}
          aria-label={t(language, "brain.cloud.localOnly.aria")}
        />
        {t(language, "brain.cloud.localOnly")}
      </label>
    </div>
  );
}
