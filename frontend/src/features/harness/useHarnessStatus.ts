import { useQuery } from "@tanstack/react-query";
import { latticeApi } from "@/api/client";
import { HARNESS_STATUS_KEY } from "./harnessHelpers";

export function useHarnessStatus() {
  return useQuery({
    queryKey: HARNESS_STATUS_KEY,
    queryFn: latticeApi.harnessStatus,
    retry: false,
    staleTime: 30_000,
  });
}
