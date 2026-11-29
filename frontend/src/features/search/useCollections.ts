import { useQuery } from "@tanstack/react-query";
import { collectionsApi } from "@/api/collections";
import { useAppStore } from "@/store/appStore";

export function useCollections(enabled: boolean) {
  const workspace = useAppStore((state) => state.workspaceId);
  return useQuery({ queryKey: ["collections", workspace], queryFn: collectionsApi.list, enabled });
}
