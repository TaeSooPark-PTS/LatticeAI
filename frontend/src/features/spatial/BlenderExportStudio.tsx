import "@/i18n/studio";
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import {
  approveSpatialExport, createSpatialExport, deleteSpatialExport, downloadVerified, getSpatialExport,
  streamSpatialExportEvents, type SpatialJob,
} from "@/api/spatial";
import { BlenderDiscovery } from "../system/SpatialSettingsPanel";

export default function BlenderExportStudio({ language, snapshot }: { language: Language; snapshot: string }) {
  const queryClient = useQueryClient();
  const superseded = useAppStore(state => state.showSuperseded);
  const submit = useMutation({
    mutationFn: (format: SpatialJob["format"]) => createSpatialExport({
      snapshot_id: snapshot, format, limit: 500, include_superseded: superseded,
    }, crypto.randomUUID()),
    onSuccess: async result => {
      if (result.status === 409) await queryClient.invalidateQueries({ queryKey: ["graph"] });
    },
  });
  const message = submit.data?.status === 409 ? t(language, "studio.stale") : submit.data?.error;
  const initial = submit.data?.data;
  return <section className="studio-card export-studio">
    <h3>{t(language, "studio.snapshot", { id: snapshot })}</h3>
    <BlenderDiscovery language={language}>
      {ready => <div className="studio-row">
        <button disabled={submit.isPending} onClick={() => submit.mutate("glb")}>{t(language, "studio.native")}</button>
        <button disabled={!ready || submit.isPending} onClick={() => submit.mutate("blend")}>{t(language, "studio.blend")}</button>
      </div>}
    </BlenderDiscovery>
    {message && <p role="alert">{message}</p>}
    {initial?.job_id && <ExportProgress key={initial.job_id} language={language} initial={initial} clear={submit.reset} />}
  </section>;
}

function ExportProgress({ language, initial, clear }: { language: Language; initial: SpatialJob; clear: () => void }) {
  const id = initial.job_id;
  const [liveJob, setLiveJob] = useState<SpatialJob>();
  const [sseFailed, setSseFailed] = useState(false);
  const approve = useMutation({
    mutationFn: (decision: { token: string; approve: boolean }) => approveSpatialExport(id, decision),
  });
  const cancel = useMutation({ mutationFn: () => deleteSpatialExport(id), onSuccess: result => {
    if (result.ok) clear();
  } });
  const download = useMutation({ mutationFn: downloadVerified });
  const current = liveJob ?? (approve.data?.ok ? approve.data.data : initial);
  const active = ["queued", "running"].includes(current.status);
  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    const { signal } = controller;
    void streamSpatialExportEvents(id, { signal, onEvent: setLiveJob })
      .catch(() => false)
      .then(ok => {
        if (!ok && !signal.aborted) setSseFailed(true);
      });
    return () => controller.abort();
  }, [active, id]);
  const poll = useQuery({
    queryKey: ["spatialExport", id],
    queryFn: () => getSpatialExport(id),
    enabled: active && sseFailed,
    refetchInterval: query => ["queued", "running"].includes(query.state.data?.data.status ?? current.status) ? 1000 : false,
    gcTime: 0,
  });
  const job = poll.data?.ok ? poll.data.data : current;
  const token = current.approval_token;
  const error = approve.data?.error || poll.data?.error || cancel.data?.error;
  return <div className="studio-row" aria-live="polite">
    <span>{t(language, `studio.${job.status}`)}</span>
    <progress value={job.progress} max={100} />
    {token && <>
      <button disabled={approve.isPending} onClick={() => approve.mutate({ token, approve: true })}>{t(language, "studio.approve")}</button>
      <button disabled={approve.isPending} onClick={() => approve.mutate({ token, approve: false })}>{t(language, "studio.decline")}</button>
    </>}
    {job.status === "completed" && job.sha256 && <>
      <code>{job.sha256}</code>
      <button disabled={download.isPending} onClick={() => download.mutate(job)}>{t(language, "studio.download")}</button>
    </>}
    <button disabled={cancel.isPending} onClick={() => cancel.mutate()}>{t(language, "studio.cancel")}</button>
    <span role="alert">{error || ((download.isError || download.data === false) && t(language, "studio.failed"))}</span>
  </div>;
}
