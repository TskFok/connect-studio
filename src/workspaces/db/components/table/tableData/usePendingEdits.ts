import { useState, useCallback, useMemo } from "react";
import {
  useTableDataStore,
  type PendingChange,
} from "../../../stores/tableDataStore";
import {
  primaryKeysToStableRowKey,
  buildPendingChangeKey,
} from "../tableDataRowKeys";
import type {
  TableDataState as TableDataStoreState,
} from "../../../stores/tableDataStore";
import { toast } from "../../../utils/toast";

/** 在确认弹窗中改回原值、尚未移除的项不算修改，不预览也不提交。 */
export const isRealChange = (change: PendingChange) =>
  change.newValue !== change.oldValue;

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
}: {
  connId: string;
  database: string;
  table: string;
  pendingChangesCache: TableDataStoreState["pendingChangesCache"];
  setPendingChange: TableDataStoreState["setPendingChange"];
  removePendingChange: TableDataStoreState["removePendingChange"];
  clearPendingChanges: TableDataStoreState["clearPendingChanges"];
  batchUpdateCells: TableDataStoreState["batchUpdateCells"];
}) {
  const [reviewModalOpen, setReviewModalOpen] = useState(false);
  const tableKey = `${connId}|${database}|${table}`;
  const submitLoading = useTableDataStore(
    (s) => tableKey in s.submittingTableKeys
  );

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

  // 在 review Modal 中修改某条记录的新值。输入途中可能暂时等于原值（如 1 → 1.05），
  // 此时只更新值，等编辑结束再由 handleDropUnchanged 移除，否则正在输入的行会消失。
  const handleUpdatePendingValue = useCallback(
    (key: string, newValue: unknown) => {
      if (!connId || !database || !table) return;
      const change = pendingChanges.get(key);
      if (!change) return;
      setPendingChange(connId, database, table, key, { ...change, newValue });
    },
    [connId, database, pendingChanges, setPendingChange, table]
  );

  // 移除已改回原值的项
  const handleDropUnchanged = useCallback(() => {
    for (const [key, change] of pendingChanges) {
      if (!isRealChange(change)) {
        removePendingChange(connId, database, table, key);
      }
    }
  }, [connId, database, pendingChanges, removePendingChange, table]);

  // 关闭 review Modal。卸载输入框不会触发失焦，因此在这里结束编辑。
  const handleCloseReview = useCallback(() => {
    handleDropUnchanged();
    setReviewModalOpen(false);
  }, [handleDropUnchanged]);

  // 批量提交所有待提交修改：每行合并为一次 update（多列合并为一条 SQL），
  // 整批在后端单个事务中执行——要么全部成功，要么整批回滚，避免部分提交。
  const handleSubmitAll = useCallback(async () => {
    if (pendingChanges.size === 0) return;
    if (!connId || !database || !table) return;
    // 按钮要等重新渲染才禁用，此前的连点直接读 store 同步拦截，避免重复提交。
    if (useTableDataStore.getState().submittingTableKeys[tableKey]) return;
    // 快捷键等方式提交时输入框可能尚未失焦。
    handleDropUnchanged();
    const changes = Array.from(pendingChanges.values()).filter(isRealChange);
    if (changes.length === 0) return;

    const byRow = new Map<
      string,
      { primaryKeys: Record<string, unknown>; updates: Record<string, unknown> }
    >();
    let skippedNoPk = 0;
    for (const change of changes) {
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
      toast.warning("没有可提交的修改（缺少主键信息）");
      return;
    }

    try {
      const affected = await batchUpdateCells(connId, database, table, rows);
      if (affected === 0) {
        // 没有写入任何行，保留待提交修改，避免丢失输入。
        toast.error(
          `${database}.${table} 没有行被更新：目标行可能已被删除或主键已变更，修改仍保留在待提交列表中`
        );
        return;
      }
      // 整批成功后才清除待提交修改。提交期间这些项一直锁定，值与已写入的一致。
      for (const key of pendingChanges.keys()) {
        removePendingChange(connId, database, table, key);
      }
      setReviewModalOpen(false);
      const missing = rows.length - affected;
      const problems = [
        missing > 0 &&
          `${missing} 行未更新（可能已被删除或主键已变更，请核对数据）`,
        skippedNoPk > 0 && `${skippedNoPk} 项因缺少主键被跳过`,
      ].filter(Boolean);
      if (problems.length > 0) {
        toast.warning(
          `${database}.${table}：${affected} 行提交成功，${problems.join("，")}`
        );
      } else {
        toast.success(`全部 ${rows.length} 行修改提交成功`);
      }
    } catch (e) {
      // 整批回滚，保留待提交修改以便用户重试或修正。此时可能已切走或关闭该表，提示须指明表名。
      toast.error(`${database}.${table} 提交失败，已整批回滚：${String(e)}`);
    }
  }, [
    pendingChanges,
    connId,
    database,
    table,
    tableKey,
    batchUpdateCells,
    handleDropUnchanged,
    removePendingChange,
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
    handleDropUnchanged,
    handleCloseReview,
    handleSubmitAll,
  };
}
