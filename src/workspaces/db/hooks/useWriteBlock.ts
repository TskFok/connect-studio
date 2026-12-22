import { useCallback, useEffect, useState } from "react";
import type { DatabaseType } from "../types";
import { isConnectionGloballyReadOnly } from "../utils/sqlFileIoUi";
import { useClientReadOnly } from "./useClientReadOnly";

/** 当前连接或数据库是否禁止写操作，以及对应的说明。 */
export function useWriteBlock(
  connId: string,
  database: string,
  databaseType: DatabaseType | undefined
) {
  const clientReadOnly = useClientReadOnly();
  const [databaseReadOnly, setDatabaseReadOnly] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setDatabaseReadOnly(false);
    if (!connId || !database) return;
    // 探测失败时不拦截，由实际写操作返回错误。
    isConnectionGloballyReadOnly(connId, database, databaseType).then(
      (readOnly) => {
        if (!cancelled) setDatabaseReadOnly(readOnly);
      },
      () => undefined
    );
    return () => {
      cancelled = true;
    };
  }, [connId, database, databaseType]);

  /** 被禁止时返回原因，如“只读连接无法删除索引”；允许时返回 undefined。 */
  const blockedHint = useCallback(
    (action: string) =>
      clientReadOnly
        ? `只读连接无法${action}`
        : databaseReadOnly
          ? `当前数据库只读，无法${action}`
          : undefined,
    [clientReadOnly, databaseReadOnly]
  );

  return { writeBlocked: clientReadOnly || databaseReadOnly, blockedHint };
}
