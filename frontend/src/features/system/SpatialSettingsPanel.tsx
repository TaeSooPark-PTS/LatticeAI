import "@/i18n/studio";
import "@/i18n/spatial";
import { useMutation, useQuery } from "@tanstack/react-query";
import { getSpatialCapabilities, approveBlenderBinary } from "@/api/spatial";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { qualities, useSpatialLayout } from "../shell/useSpatialLayout";

export function BlenderDiscovery({ language, children }: { language: Language; children?: (ready: boolean) => React.ReactNode }) {
  const workspace = useAppStore(state => state.workspaceId);
  const capabilities = useQuery({ queryKey: ["spatialCapabilities", workspace], queryFn: getSpatialCapabilities });
  const pin = useMutation({ mutationFn: approveBlenderBinary, onSuccess: () => capabilities.refetch() });
  const blender = capabilities.data?.data.blender;
  const hash = blender?.binary_sha256;
  const optedIn = Boolean(blender?.enabled && blender.approved);
  const enforced = blender?.sandbox_enforced;
  const status = !hash ? "unavailable" : !enforced ? "sandbox_not_enforced" : blender.state === "waiting_approval" ? "approval_required" : blender.state;
  return <>
    <div className="studio-row">
      <strong>{t(language, "studio.blender")}</strong>
      <span className="studio-pill" data-state={status}>{t(language, `studio.${status}`)}</span>
      {enforced && <span>{t(language, "studio.sandbox")}</span>}
      <button disabled={capabilities.isFetching} onClick={() => void capabilities.refetch()}>{t(language, "studio.refresh")}</button>
    </div>
    {hash && <div className="studio-row">
      <code>{hash}</code>
      <button aria-pressed={optedIn} disabled={pin.isPending || (!enforced && !optedIn)}
        onClick={() => pin.mutate({ binary_sha256: hash, enabled: !optedIn })}>
        {t(language, optedIn ? "studio.disable" : "studio.trust")}
      </button>
    </div>}
    {pin.data?.error && <p role="alert">{pin.data.error}</p>}
    {children?.(status === "ready" && optedIn)}
  </>;
}

export function SpatialSettingsPanel({ language }: { language: Language }) {
  const layout = useSpatialLayout();
  return <section className="studio-card spatial-settings">
    <label className="studio-row">{t(language, "spatial.quality")}
      <select data-kept value={layout.quality} onChange={e => layout.setQuality(e.target.value)}>
        {qualities.map(q => <option key={q} value={q}>{t(language, `spatial.${q}`)}</option>)}
      </select>
    </label>
    <BlenderDiscovery language={language} />
  </section>;
}
