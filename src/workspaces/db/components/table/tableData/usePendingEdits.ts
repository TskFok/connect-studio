import { useState, useCallback, useMemo } from "react";
import { type PendingChange } from "../../../stores/tableDataStore";
import {
  primaryKeysToStableRowKey,
  buildPendingChangeKey,
} from "../tableDataRowKeys";
import type { MessageInstance } from "antd/es/message/interface";
import type {
  TableDataState as TableDataStoreState,
} from "../../../stores/tableDataStore";

/**
 * 单元格待提交修改：编辑、撤销、在确认弹窗中修改/移除，以及整批事务提交。
 */
export function usePendingEdits({
  connId,
  database,
  table,
  pendingChangesCache,
  setPendingChange,
  removePendingChange,
  clearPendingChanges,
  batchUpdateCells,
  messageApi,
}: {
  connId: string;
  database: string;
  table: string;
  pendingChangesCache: TableDataStoreState["pendingChangesCache"];
  setPendingChange: TableDataStoreState["setPendingChange"];
  removePendingChange: TableDataStoreState["removePendingChange"];
  clearPendingChanges: TableDataStoreState["clearPendingChanges"];
  batchUpdateCells: TableDataStoreState["batchUpdateCells"];
  messageApi: MessageInstance;
}) {
  const [reviewModalOpen, setReviewModalOpen] = useState(false);
  const [submitLoading, setSubmitLoading] = useState(false);

  const pendingChanges = useMemo(
    () =>
      connId && database && table
        ? new Map(
            Object.entries(
              pendingChangesCache[`${connId}|${database}|${table}`] ?? {}
            )
          )
        : new Map<string, PendingChange>(),
    [connId, database, table, pendingChangesCache]
  );
  const pendingCount = pendingChanges.size;

  // 添加/更新/移除一条待提交修改
  const handleCellEdit = useCallback(
    (
      rowKey: number,
      colName: string,
      oldValue: unknown,
      newValue: unknown,
      primaryKeys: Record<string, unknown>
    ) => {
      if (!connId || !database || !table) return;
      const key = buildPendingChangeKey(primaryKeys, colName);
      if (newValue === oldValue) {
        removePendingChange(connId, database, table, key);
        return;
      }
      setPendingChange(connId, database, table, key, {
        rowKey,
        colName,
        oldValue,
        newValue,
        primaryKeys,
      });
    },
    [connId, database, table, removePendingChange, setPendingChange]
  );

  // 撤销全部待提交修改
  const handleDiscardAll = useCallback(() => {
    if (!connId || !database || !table) return;
    clearPendingChanges(connId, database, table);
  }, [clearPendingChanges, connId, database, table]);

  // 从 review Modal 中移除一条修改
  const handleRemovePending = useCallback(
    (key: string) => {
      if (!connId || !database || !table) return;
      removePendingChange(connId, database, table, key);
    },
    [connId, database, removePendingChange, table]
  );

  // 在 review Modal 中修改某条记录的新值
  const handleUpdatePendingValue = useCallback(
    (key: string, newValue: unknown) => {
      if (!connId || !database || !table) return;
      const change = pendingChanges.get(key);
      if (!change) return;
      if (newValue === change.oldValue) {
        removePendingChange(connId, database, table, key);
        return;
      }
      setPendingChange(connId, database, table, key, { ...change, newValue });
    },
    [
      connId,
      database,
      pendingChanges,
      removePendingChange,
      setPendingChange,
      table,
    ]
  );

  // 批量提交所有待提交修改：每行合并为一次 update（多列合并为一条 SQL），
  // 整批在后端单个事务中执行——要么全部成功，要么整批回滚，避免部分提交。
  const handleSubmitAll = useCallback(async () => {
    if (pendingChanges.size === 0) return;
    if (!connId || !database || !table) return;

    const byRow = new Map<
      string,
      { primaryKeys: Record<string, unknown>; updates: Record<string, unknown> }
    >();
    let skippedNoPk = 0;
    for (const [, change] of pendingChanges) {
      if (Object.keys(change.primaryKeys).length === 0) {
        skippedNoPk++;
        continue;
      }
      const key = primaryKeysToStableRowKey(change.primaryKeys);
      const row = byRow.get(key);
      if (row) {
        row.updates[change.colName] = change.newValue;
      } else {
        byRow.set(key, {
          primaryKeys: change.primaryKeys,
          updates: { [change.colName]: change.newValue },
        });
      }
    }

    const rows = Array.from(byRow.values());
    if (rows.length === 0) {
      setReviewModalOpen(false);
      messageApi.warning("没有可提交的修改（缺少主键信息）");
      return;
    }

    setSubmitLoading(true);
    try {
      await batchUpdateCells(connId, database, table, rows);
      // 整批成功后才清空待提交修改
      clearPendingChanges(connId, database, table);
      setReviewModalOpen(false);
      if (skippedNoPk > 0) {
        messageApi.warning(
          `${rows.length} 行提交成功，${skippedNoPk} 项因缺少主键被跳过`
        );
      } else {
        messageApi.success(`全部 ${rows.length} 行修改提交成功`);
      }
    } catch (e) {
      // 整批回滚，保留待提交修改以便用户重试或修正
      messageApi.error(`提交失败，已整批回滚：${String(e)}`);
    } finally {
      setSubmitLoading(false);
    }
  }, [
    clearPendingChanges,
    pendingChanges,
    connId,
    database,
    table,
    batchUpdateCells,
    messageApi,
  ]);

  return {
    pendingChanges,
    pendingCount,
    reviewModalOpen,
    setReviewModalOpen,
    submitLoading,
    handleCellEdit,
    handleDiscardAll,
    handleRemovePending,
    handleUpdatePendingValue,
    handleSubmitAll,
  };
}
