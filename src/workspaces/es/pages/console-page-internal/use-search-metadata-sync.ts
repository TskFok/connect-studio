import { useMutation } from "@tanstack/react-query";
import { useEffect, useMemo, useRef } from "react";
import { toast } from "sonner";
import { extractIndexNamesFromPath } from "../../lib/console-autocomplete";
import { formatShanghaiDateTime } from "../../lib/time";
import type { ConnectionProfile } from "../../types/connections";
import type { ConnectionSearchMetadata } from "../../types/requests";
import type { AppStateActions, AppStateView } from "../../providers/app-state";
import { formatAutocompleteClusterLabel } from "./helpers";

/**
 * 当前连接的索引元数据：过期自动拉取、手动刷新，以及按请求路径中的索引补全字段。
 */
export function useSearchMetadataSync({
  activeConnection,
  selectedConnection,
  connectionSearchMetadata,
  requestFirstLine,
  refreshSearchMetadata,
  ensureTargetFields,
}: {
  activeConnection: AppStateView["currentConnection"];
  selectedConnection: ConnectionProfile;
  connectionSearchMetadata: ConnectionSearchMetadata | null;
  requestFirstLine: string;
  refreshSearchMetadata: AppStateActions["refreshSearchMetadata"];
  ensureTargetFields: AppStateActions["ensureTargetFields"];
}) {
  const metadataAutoRefreshRef = useRef<Record<string, string>>({});

  const metadataRefreshMutation = useMutation({
    mutationFn: async (payload: { force: boolean }) => {
      if (!activeConnection) {
        throw new Error("当前没有可用连接。");
      }
      return refreshSearchMetadata(activeConnection, payload);
    },
    onError(error, payload) {
      if (!payload.force) {
        return;
      }

      toast.error(error instanceof Error ? error.message : "索引元数据刷新失败");
    },
  });

  useEffect(() => {
    if (!activeConnection) {
      return;
    }
    if (metadataRefreshMutation.isPending) {
      return;
    }

    if (connectionSearchMetadata && new Date(connectionSearchMetadata.expiresAt).getTime() > Date.now()) {
      return;
    }

    const refreshKey = `${selectedConnection.id}:${selectedConnection.updatedAt}:${connectionSearchMetadata?.expiresAt ?? "missing"}`;
    if (metadataAutoRefreshRef.current[selectedConnection.id] === refreshKey) {
      return;
    }

    metadataAutoRefreshRef.current[selectedConnection.id] = refreshKey;
    void metadataRefreshMutation.mutateAsync({ force: false }).catch(() => undefined);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 元数据按过期时间判断是否刷新
  }, [activeConnection, connectionSearchMetadata?.expiresAt, metadataRefreshMutation, selectedConnection.id, selectedConnection.updatedAt]);

  const targetFieldsAttemptedRef = useRef<string | null>(null);

  const currentPathIndexNamesKey = useMemo(() => {
    if (!requestFirstLine) {
      return "";
    }
    const [, ...pathParts] = requestFirstLine.split(/\s+/);
    return extractIndexNamesFromPath(pathParts.join(" ").trim()).join(",");
  }, [requestFirstLine]);
  const currentPathIndexNames = useMemo(
    () => (currentPathIndexNamesKey ? currentPathIndexNamesKey.split(",") : []),
    [currentPathIndexNamesKey],
  );

  useEffect(() => {
    if (!activeConnection || currentPathIndexNames.length === 0 || !connectionSearchMetadata) {
      targetFieldsAttemptedRef.current = null;
      return;
    }
    const key = JSON.stringify([selectedConnection.id, selectedConnection.updatedAt, connectionSearchMetadata.fetchedAt, currentPathIndexNames]);
    if (targetFieldsAttemptedRef.current === key) return;
    targetFieldsAttemptedRef.current = key;
    void ensureTargetFields(selectedConnection, currentPathIndexNames).catch(() => undefined);
  }, [activeConnection, currentPathIndexNames, ensureTargetFields, connectionSearchMetadata, selectedConnection]);

  function handleRefreshSearchMetadata() {
    targetFieldsAttemptedRef.current = null;
    void metadataRefreshMutation.mutateAsync({ force: true }).then(() => {
      toast.success("索引元数据已刷新。");
    }).catch(() => undefined);
  }

  const hasMetadataAutoAttempted = Boolean(metadataAutoRefreshRef.current[selectedConnection.id]);
  const metadataStatus = (connectionSearchMetadata
    ? new Date(connectionSearchMetadata.expiresAt).getTime() > Date.now()
      ? `索引元数据已同步：${formatShanghaiDateTime(connectionSearchMetadata.fetchedAt)} · ${formatAutocompleteClusterLabel(connectionSearchMetadata)}`
      : `索引元数据已过期：${formatShanghaiDateTime(connectionSearchMetadata.fetchedAt)} · ${formatAutocompleteClusterLabel(connectionSearchMetadata)}`
    : metadataRefreshMutation.isPending
      ? "正在拉取索引 / alias 元数据..."
      : hasMetadataAutoAttempted
        ? "索引元数据自动拉取失败，可手动重试。"
        : "首次进入时会自动拉取索引 / alias 元数据。") +
    (connectionSearchMetadata?.fieldsCacheTruncated || Object.values(connectionSearchMetadata?.fieldsTruncatedByIndex ?? {}).some(Boolean) ? " · 字段候选不完整（已限制缓存字段数量）" : "");

  return { metadataRefreshMutation, metadataStatus, handleRefreshSearchMetadata };
}
