import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { fetchClusterOverview, fetchIndicesStatus, fetchOperationsStatus } from "./http-client";
import type { ConnectionProfile } from "../types/connections";
import type {
  ClusterOverviewSnapshot,
  IndicesStatusSnapshot,
  OperationsStatusSnapshot,
} from "../types/status";

export const STATUS_TAB_STALE_TIME = 30_000;

export type StatusTab = "overview" | "operations" | "indices";

export type StatusTabSnapshot<T extends StatusTab> = T extends "overview"
  ? ClusterOverviewSnapshot
  : T extends "operations"
    ? OperationsStatusSnapshot
    : IndicesStatusSnapshot;

export function statusTabQueryKey(
  connection: Pick<ConnectionProfile, "id" | "updatedAt">,
  tab: StatusTab,
) {
  return ["server-status", connection.id, connection.updatedAt, tab] as const;
}

export function useStatusTabQuery<T extends StatusTab>(
  connection: ConnectionProfile,
  tab: T,
  enabled: boolean,
): UseQueryResult<StatusTabSnapshot<T>> {
  return useQuery({
    queryKey: statusTabQueryKey(connection, tab),
    queryFn: async () => {
      if (tab === "overview") {
        return fetchClusterOverview(connection) as Promise<StatusTabSnapshot<T>>;
      }
      if (tab === "operations") {
        return fetchOperationsStatus(connection) as Promise<StatusTabSnapshot<T>>;
      }
      return fetchIndicesStatus(connection) as Promise<StatusTabSnapshot<T>>;
    },
    enabled,
    staleTime: STATUS_TAB_STALE_TIME,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    retry: false,
  });
}
