import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { queryClient, refreshQueries } from "@/lib/queryClient";

/**
 * 读取一项数据库对象信息。scope 是连接、库、表等读取范围，任一项为空则不读取；
 * 范围变化后不再显示先前范围的数据，其迟到的响应也会丢弃。
 *
 * 对象可能被其他客户端修改，因此每次打开界面都重新读取，关闭后不保留缓存。
 */
export function useSchemaQuery<T>({
  name,
  scope,
  enabled = true,
  load,
  onError,
}: {
  name: string;
  scope: readonly string[];
  enabled?: boolean;
  load: () => Promise<T>;
  onError?: (message: string) => void;
}) {
  const queryKey = ["db", name, ...scope];
  const { data, error, errorUpdatedAt, isError, isFetching } = useQuery(
    {
      queryKey,
      queryFn: () =>
        load().catch((e: unknown) => {
          onError?.(String(e));
          throw e;
        }),
      enabled: enabled && scope.every(Boolean),
      staleTime: Infinity,
      refetchOnMount: "always",
      gcTime: 0,
    },
    queryClient
  );
  // 后端以字符串报错，两次失败的内容可能相同，因此按发生时间区分是否已关闭。
  const [dismissedAt, setDismissedAt] = useState<number | null>(null);
  const showError = isError && !isFetching && errorUpdatedAt !== dismissedAt;

  return {
    data,
    loading: isFetching,
    /** 最近一次读取失败；data 仍是此前读到的数据。 */
    failed: isError,
    error: showError ? String(error) : null,
    dismissError: () => setDismissedAt(errorUpdatedAt),
    reload: () => refreshQueries(queryKey),
  };
}
