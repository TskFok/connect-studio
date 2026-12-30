// databaseStore 切片：表与列的结构变更（DDL）。
import type {
  AddColumnRequest,
  AlterColumnRequest,
  CreateTableRequest,
} from "../../types";
import * as api from "../../services/tauriCommands";
import { useTableDataStore } from "../tableDataStore";
import { useTableUiStore } from "../tableUiStore";
import {
  emptyConnState,
  type ConnectionDatabaseState,
} from "../databaseStoreState";
import {
  applyOpenTabDerivedState,
  syncCurrentView,
} from "../databaseStoreView";
import type { DatabaseSlice, DatabaseState } from "./types";
import { mutateSchema } from "./requests";

type SchemaSliceKeys =
  | "renameTable"
  | "alterTableEngine"
  | "alterColumn"
  | "addColumn"
  | "dropColumn"
  | "createTable"
  | "dropTable"
  | "truncateTable";

export const createSchemaSlice: DatabaseSlice<SchemaSliceKeys> = (
  set,
  get
) => ({
  renameTable: async (
    connId: string,
    database: string,
    oldName: string,
    newName: string
  ) => {
    // 提交结果未知时无法判断待提交修改应清除还是转到新表名。
    if (
      `${connId}|${database}|${oldName}` in
      useTableUiStore.getState().submittingTableKeys
    ) {
      throw new Error(`表 "${oldName}" 正在提交修改，请等待完成后再重命名`);
    }
    const mutation = await mutateSchema(connId, database, () =>
      api.renameTable(connId, database, oldName, newName)
    );
    if (!mutation) return;
    await mutation.read(
      [
        ["tables", database],
        ["structure", database, newName],
      ],
      async (owns) => ({
        tableList: owns(["tables", database])
          ? await api.listTables(connId, database)
          : undefined,
        structure: owns(["structure", database, newName])
          ? await api.getTableStructure(connId, database, newName)
          : undefined,
      }),
      ({ tableList, structure }, owns) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const ownsTables = owns(["tables", database]);
        const ownsStructure = owns(["structure", database, newName]);
        const tableInfo =
          (ownsTables ? tableList : state.tables[database])?.find(
            (item) => item.name === newName
          ) ?? null;
        const oldKey = `${database}|${oldName}`;
        const newKey = `${database}|${newName}`;

        const newTableStructures = { ...(state.tableStructures ?? {}) };
        const newTableInfos = { ...(state.tableInfos ?? {}) };
        if (newTableStructures[oldKey]) {
          delete newTableStructures[oldKey];
        }
        if (newTableInfos[oldKey]) {
          delete newTableInfos[oldKey];
        }
        if (ownsStructure && structure) newTableStructures[newKey] = structure;
        newTableInfos[newKey] = tableInfo ??
          newTableInfos[newKey] ?? {
            name: newName,
            table_type: "TABLE",
            engine: null,
            rows: null,
            data_length: null,
            index_length: null,
            comment: "",
          };

        const openTabs = state.openTabs ?? [];
        const newOpenTabs = openTabs.map((e) =>
          e.type === "table" && e.database === database && e.table === oldName
            ? { type: "table" as const, database, table: newName }
            : e
        );
        const newOpenTables = newOpenTabs
          .filter(
            (t): t is { type: "table"; database: string; table: string } =>
              t.type === "table"
          )
          .map((t) => ({ database: t.database, table: t.table }));

        const updated: ConnectionDatabaseState = {
          ...state,
          tables:
            ownsTables && tableList
              ? { ...state.tables, [database]: tableList }
              : state.tables,
          openTabs: newOpenTabs,
          openTables: newOpenTables,
          tableStructures: newTableStructures,
          tableInfos: newTableInfos,
          selectedTable:
            state.selectedDatabase === database &&
            state.selectedTable === oldName
              ? newName
              : state.selectedTable,
          tableStructure:
            state.selectedDatabase === database &&
            state.selectedTable === oldName &&
            ownsStructure &&
            structure
              ? structure
              : state.tableStructure,
          selectedTableInfo:
            state.selectedDatabase === database &&
            state.selectedTable === oldName
              ? tableInfo
              : state.selectedTableInfo,
        };
        applyOpenTabDerivedState(updated);
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    ).finally(() => {
      // 表名已变更，标签和元数据是否刷新成功都要迁移，不能把修改留在旧表名下。
      useTableDataStore
        .getState()
        .renameTableCache(connId, database, oldName, newName);
    });
  },

  alterTableEngine: async (
    connId: string,
    database: string,
    table: string,
    engine: string
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.alterTableEngine(connId, database, table, engine)
    );
    if (!mutation) return;
    await mutation.read(
      [["tables", database]],
      () => api.listTables(connId, database),
      (tableList) => {
        const tableInfo = tableList.find((t) => t.name === table) ?? null;

        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const updated: ConnectionDatabaseState = {
          ...state,
          tables: { ...state.tables, [database]: tableList },
          selectedTableInfo:
            state.selectedDatabase === database && state.selectedTable === table
              ? tableInfo
              : state.selectedTableInfo,
        };
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    );
  },

  alterColumn: async (
    connId: string,
    database: string,
    table: string,
    request: AlterColumnRequest
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.alterColumn(connId, database, table, request)
    );
    if (!mutation) return;
    await mutation.read(
      [["structure", database, table]],
      () => api.getTableStructure(connId, database, table),
      (structure) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const key = `${database}|${table}`;
        const newTableStructures = {
          ...(state.tableStructures ?? {}),
          [key]: structure,
        };
        const updated: ConnectionDatabaseState = {
          ...state,
          tableStructures: newTableStructures,
          tableStructure:
            state.selectedDatabase === database && state.selectedTable === table
              ? structure
              : state.tableStructure,
        };
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    );
  },

  addColumn: async (
    connId: string,
    database: string,
    table: string,
    request: AddColumnRequest
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.addColumn(connId, database, table, request)
    );
    if (!mutation) return;
    await mutation.read(
      [["structure", database, table]],
      () => api.getTableStructure(connId, database, table),
      (structure) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const key = `${database}|${table}`;
        const newTableStructures = {
          ...(state.tableStructures ?? {}),
          [key]: structure,
        };
        const updated: ConnectionDatabaseState = {
          ...state,
          tableStructures: newTableStructures,
          tableStructure:
            state.selectedDatabase === database && state.selectedTable === table
              ? structure
              : state.tableStructure,
        };
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    );
  },

  dropColumn: async (
    connId: string,
    database: string,
    table: string,
    columnName: string
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.dropColumn(connId, database, table, columnName)
    );
    if (!mutation) return;
    await mutation.read(
      [["structure", database, table]],
      () => api.getTableStructure(connId, database, table),
      (structure) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const key = `${database}|${table}`;
        const newTableStructures = {
          ...(state.tableStructures ?? {}),
          [key]: structure,
        };
        const updated: ConnectionDatabaseState = {
          ...state,
          tableStructures: newTableStructures,
          tableStructure:
            state.selectedDatabase === database && state.selectedTable === table
              ? structure
              : state.tableStructure,
        };
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    );
  },

  createTable: async (
    connId: string,
    database: string,
    request: CreateTableRequest
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.createTable(connId, database, request)
    );
    if (!mutation) return;
    await mutation.read(
      [["tables", database]],
      () => api.listTables(connId, database),
      (tableList) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const updated: ConnectionDatabaseState = {
          ...state,
          tables: { ...state.tables, [database]: tableList },
        };
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    );
  },

  dropTable: async (connId: string, database: string, table: string) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.dropTable(connId, database, table)
    );
    if (!mutation) return;

    await mutation.read(
      [["tables", database]],
      () => api.listTables(connId, database),
      (tableList) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const droppedKey = `${database}|${table}`;
        const openTabs = state.openTabs ?? [];

        const newOpenTabs = openTabs.filter(
          (e) =>
            !(
              e.type === "table" &&
              e.database === database &&
              e.table === table
            )
        );
        const newOpenTables = newOpenTabs
          .filter(
            (t): t is { type: "table"; database: string; table: string } =>
              t.type === "table"
          )
          .map((t) => ({ database: t.database, table: t.table }));
        const wasActive =
          state.selectedDatabase === database && state.selectedTable === table;
        const currentIdx = state.activeTabIndex ?? 0;
        let newIdx = currentIdx;
        const droppedIdx = openTabs.findIndex(
          (e) =>
            e.type === "table" && e.database === database && e.table === table
        );
        if (droppedIdx >= 0) {
          if (droppedIdx < currentIdx) {
            newIdx = currentIdx - 1;
          } else if (droppedIdx === currentIdx) {
            newIdx =
              newOpenTabs.length > 0
                ? Math.min(currentIdx, newOpenTabs.length - 1)
                : 0;
          }
        }

        const newTableStructures = { ...(state.tableStructures ?? {}) };
        const newTableInfos = { ...(state.tableInfos ?? {}) };
        delete newTableStructures[droppedKey];
        delete newTableInfos[droppedKey];

        const nextEntry = newOpenTabs[newIdx];
        const updated: ConnectionDatabaseState = {
          ...state,
          tables: { ...state.tables, [database]: tableList },
          openTabs: newOpenTabs,
          openTables: newOpenTables,
          activeTabIndex: newIdx,
          activeTableTabIndex: newOpenTabs
            .slice(0, newIdx)
            .filter((t) => t.type === "table").length,
          tableStructures: newTableStructures,
          tableInfos: newTableInfos,
          selectedDatabase:
            nextEntry?.type === "table"
              ? nextEntry.database
              : wasActive
                ? null
                : state.selectedDatabase,
          selectedTable:
            nextEntry?.type === "table"
              ? nextEntry.table
              : wasActive
                ? null
                : state.selectedTable,
          tableStructure:
            nextEntry?.type === "table"
              ? (newTableStructures[
                  `${nextEntry.database}|${nextEntry.table}`
                ] ?? null)
              : wasActive
                ? null
                : state.tableStructure,
          selectedTableInfo:
            nextEntry?.type === "table"
              ? (newTableInfos[`${nextEntry.database}|${nextEntry.table}`] ??
                null)
              : wasActive
                ? null
                : state.selectedTableInfo,
        };

        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = {
          connectionStates: newStates,
          openTabs: newOpenTabs,
          openTables: newOpenTables,
          activeTabIndex: newIdx,
        };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
      }
    ).finally(() => {
      // 表已删除，标签和元数据是否刷新成功都要清理；放在标签关闭之后，避免触发重新加载。
      useTableDataStore.getState().dropTableCache(connId, database, table);
    });
  },

  truncateTable: async (connId: string, database: string, table: string) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.truncateTable(connId, database, table)
    );
    if (!mutation) return;
    await mutation.read(
      [["tables", database]],
      () => api.listTables(connId, database),
      (tableList) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const key = `${database}|${table}`;
        const info = tableList.find((t) => t.name === table) ?? null;
        const updated: ConnectionDatabaseState = {
          ...state,
          tables: { ...state.tables, [database]: tableList },
          tableInfos: info
            ? { ...(state.tableInfos ?? {}), [key]: info }
            : { ...(state.tableInfos ?? {}) },
          selectedTableInfo:
            state.selectedDatabase === database && state.selectedTable === table
              ? (info ?? state.selectedTableInfo)
              : state.selectedTableInfo,
        };

        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = { connectionStates: newStates };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(res);
        useTableDataStore
          .getState()
          .afterTableDataCleared(connId, database, table);
      }
    );
  },
});
