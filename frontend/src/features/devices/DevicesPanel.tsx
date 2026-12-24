import { useQuery } from "@tanstack/react-query";
import { type DeviceOverview, devicesApi } from "@/api/devices";
import { t } from "@/i18n";
import "@/i18n/devices";
import { useAppStore } from "@/store/appStore";
import { Connection, Work } from "./Connection";
import { DeviceList } from "./DeviceList";
import { Pairing } from "./Pairing";
import { DEVICES, Problem, useAct } from "./parts";
import { Runs, Shares } from "./Shares";

const BUSY = ["code", "compare", "waiting"];

const isMoving = (seen?: DeviceOverview) => BUSY.includes(String(seen?.pairing?.stage)) || (seen?.settings?.enabled && seen.reach.state === "off");

export default function DevicesPanel() {
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const { act, error } = useAct();
  const seen = useQuery({
    queryKey: DEVICES,
    queryFn: devicesApi.overview,
    refetchInterval: ({ state }) => (isMoving(state.data?.data) ? 1_000 : 5_000),
  });
  if (!seen.data) return <p role="status" className="text-sm text-muted-foreground">{t(language, "devices.loading")}</p>;
  if (!seen.data.ok) return <Problem text={String(seen.data.error)} />;
  const { data } = seen.data;
  return (
    <div className="flex flex-col gap-5">
      <Problem text={error} />
      <Connection seen={data} act={act} />
      {data.reach.state === "on" ? <Pairing pairing={data.pairing} act={act} /> : null}
      {data.device ? (
        <>
          <DeviceList devices={data.devices} act={act} />
          <Shares seen={data} act={act} />
          <Runs seen={data} act={act} />
          {mode === "basic" ? null : <Work seen={data} act={act} />}
        </>
      ) : null}
    </div>
  );
}
