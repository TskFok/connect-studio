import { useMemo } from "react";
import { getDatabaseCapabilities } from "../../../utils/databaseCapabilities";
import { normalizeDatabaseType } from "../../../utils/connectionConfig";
import type { ColumnInfo } from "../../../types";

/**
 * 表数据的写权限判定：数据库能力、只读模式、是否有可定位行的主键/唯一索引，
 * 以及各类按钮禁用时展示的原因文案。纯派生，无副作用。
 */
export function useTableEditPermissions({
  databaseType,
  tableStructure,
  clientReadOnly,
  resultEvicted,
}: {
  databaseType: string | undefined;
  tableStructure: ColumnInfo[] | null;
  clientReadOnly: boolean;
  resultEvicted: boolean;
}) {
  const capabilities = useMemo(
    () => getDatabaseCapabilities(databaseType),
    [databaseType]
  );
  const currentDatabaseType = normalizeDatabaseType(
    databaseType
  );
  // 只能新增、不能更新删除的引擎不需要定位已有行。
  const insertOnly =
    capabilities.tableRowInsertion && !capabilities.tableDataEditing;
  /**
   * 当前表是否具备「按主键定位的写操作」前置条件：
   * - 已加载结构（避免在结构尚未到位时误判为"无主键"）
   * - 至少存在一个主键列
   * SQLite 阶段四要求无主键表不开放可视化编辑，因此新增/更新/删除统一禁用。
   */
  const rowLocatorColumnsForEdits = useMemo(
    () =>
      tableStructure
        ?.filter(
          (c) =>
            c.key === "PRI" ||
            (currentDatabaseType === "sqlserver" && c.key === "UNI")
        )
        .map((c) => c.name) ?? [],
    [tableStructure, currentDatabaseType]
  );
  const hasRowLocatorForEdits = rowLocatorColumnsForEdits.length > 0;
  const requiresPrimaryKeyForDataEditing =
    currentDatabaseType === "sqlite" || currentDatabaseType === "sqlserver";
  const baseDataEditingAllowed =
    !clientReadOnly && capabilities.tableDataEditing;
  const dataEditingAllowed =
    baseDataEditingAllowed &&
    (!requiresPrimaryKeyForDataEditing || hasRowLocatorForEdits);
  const insertAllowed = dataEditingAllowed || (insertOnly && !clientReadOnly);
  const noPrimaryKeyDisabledReason =
    currentDatabaseType === "sqlserver"
      ? "该表没有主键或非过滤唯一索引，无法定位行；请改用 SQL 编辑器或为表添加主键/唯一索引"
      : "该表没有主键，无法定位行；请改用 SQL 编辑器或为表添加主键";
  const rowEditDisabledReason = !capabilities.tableDataEditing
    ? "当前数据库类型不允许编辑表数据"
    : clientReadOnly
      ? "当前连接为只读模式，不允许编辑表数据"
      : !hasRowLocatorForEdits
        ? noPrimaryKeyDisabledReason
        : "";
  const insertDisabledReason = insertOnly
    ? clientReadOnly
      ? "当前连接为只读模式，不允许新增行"
      : ""
    : !capabilities.tableDataEditing
      ? "当前数据库类型不允许编辑表数据"
      : clientReadOnly
        ? "当前连接为只读模式，不允许编辑表数据"
        : requiresPrimaryKeyForDataEditing && !hasRowLocatorForEdits
          ? noPrimaryKeyDisabledReason
          : "";
  const rowOperationsAllowed =
    !resultEvicted && baseDataEditingAllowed && hasRowLocatorForEdits;

  return {
    capabilities,
    currentDatabaseType,
    rowLocatorColumnsForEdits,
    insertAllowed,
    noPrimaryKeyDisabledReason,
    rowEditDisabledReason,
    insertDisabledReason,
    rowOperationsAllowed,
  };
}
