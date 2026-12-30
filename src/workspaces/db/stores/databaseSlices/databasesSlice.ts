// databaseStore 切片：数据库信息与库级增删改。
import * as api from "../../services/tauriCommands";
import {
  emptyConnState,
  type ConnectionDatabaseState,
} from "../databaseStoreState";
import {
  applyOpenTabDerivedState,
  syncCurrentView,
} from "../databaseStoreView";
import { useTableDataStore } from "../tableDataStore";
import { useTableUiStore } from "../tableUiStore";
import {
  getMetadataRequestGeneration,
} from "../../utils/sqlCompletionInvalidation";
import type { DatabaseSlice, DatabaseState } from "./types";
import { mutateSchema } from "./requests";

type DatabasesSliceKeys =
  | "loadDatabaseInfo"
  | "createDatabase"
  | "dropDatabase"
  | "editDatabase"
  | "renameDatabase";

export const createDatabasesSlice: DatabaseSlice<DatabasesSliceKeys> = (
  set,
  get
) => ({
  loadDatabaseInfo: async (connId: string, database: string) => {
    const generation = getMetadataRequestGeneration(connId, [database]);
    const isCurrent = () =>
      generation === getMetadataRequestGeneration(connId, [database]);
    try {
      set({ databaseInfoLoading: true, databaseInfo: null });
      const info = await api.getDatabaseInfo(connId, database);
      if (!isCurrent()) return;

      const { connectionStates, activeConnId } = get();
      const state = connectionStates[connId] ?? emptyConnState();
      const updated: ConnectionDatabaseState = {
        ...state,
        databaseInfo: info,
      };
      const newStates = { ...connectionStates, [connId]: updated };
      const res: Partial<DatabaseState> = {
        connectionStates: newStates,
        databaseInfoLoading: false,
      };
      if (activeConnId === connId) {
        res.databaseInfo = info;
      }
      set(res);
    } catch (e) {
      if (!isCurrent()) return;
      console.error("加载数据库信息失败:", e);
      set({ databaseInfoLoading: false });
    }
  },

  createDatabase: async (
    connId: string,
    name: string,
    characterSet: string,
    collation: string
  ) => {
    const mutation = await mutateSchema(connId, undefined, () =>
      api.createDatabase(connId, name, characterSet, collation)
    );
    if (!mutation) return;
    await mutation.read(
      [["databases"]],
      () => api.listDatabases(connId),
      (databases) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const updated: ConnectionDatabaseState = {
          ...state,
          databases,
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

  dropDatabase: async (connId: string, database: string) => {
    const mutation = await mutateSchema(connId, undefined, () =>
      api.dropDatabase(connId, database)
    );
    if (!mutation) return;
    await mutation.read(
      [["databases"]],
      () => api.listDatabases(connId),
      (databases) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const openTabs = state.openTabs ?? [];

        const newOpenTabs = openTabs.filter(
          (e) => !(e.type === "table" && e.database === database)
        );
        const newOpenTables = newOpenTabs
          .filter(
            (t): t is { type: "table"; database: string; table: string } =>
              t.type === "table"
          )
          .map((t) => ({ database: t.database, table: t.table }));

        const oldIdx = state.activeTabIndex ?? 0;
        let removedBefore = 0;
        let activeRemoved = false;
        for (let i = 0; i < openTabs.length; i++) {
          const e = openTabs[i];
          const rm = e.type === "table" && e.database === database;
          if (rm) {
            if (i < oldIdx) removedBefore += 1;
            if (i === oldIdx) activeRemoved = true;
          }
        }
        let newIdx = oldIdx - removedBefore;
        if (activeRemoved && newOpenTabs.length > 0) {
          newIdx = Math.min(newIdx, newOpenTabs.length - 1);
        }
        newIdx = Math.max(
          0,
          Math.min(newIdx, Math.max(0, newOpenTabs.length - 1))
        );

        const prefix = `${database}|`;
        const newTableStructures = { ...(state.tableStructures ?? {}) };
        const newTableInfos = { ...(state.tableInfos ?? {}) };
        for (const k of Object.keys(newTableStructures)) {
          if (k.startsWith(prefix)) {
            delete newTableStructures[k];
          }
        }
        for (const k of Object.keys(newTableInfos)) {
          if (k.startsWith(prefix)) {
            delete newTableInfos[k];
          }
        }

        const newTables = { ...state.tables };
        delete newTables[database];

        const newExpandedKeys = state.expandedKeys.filter(
          (k) => k !== `db:${database}`
        );

        const nextEntry = newOpenTabs[newIdx];
        const hadSelectionInDroppedDb = state.selectedDatabase === database;

        const updated: ConnectionDatabaseState = {
          ...state,
          databases,
          tables: newTables,
          expandedKeys: newExpandedKeys,
          openTabs: newOpenTabs,
          openTables: newOpenTables,
          activeTabIndex: newIdx,
          activeTableTabIndex: newOpenTabs
            .slice(0, newIdx)
            .filter((t) => t.type === "table").length,
          tableStructures: newTableStructures,
          tableInfos: newTableInfos,
          selectedDatabase: hadSelectionInDroppedDb
            ? nextEntry?.type === "table"
              ? nextEntry.database
              : null
            : state.selectedDatabase,
          selectedTable: hadSelectionInDroppedDb
            ? nextEntry?.type === "table"
              ? nextEntry.table
              : null
            : state.selectedTable,
          tableStructure: hadSelectionInDroppedDb
            ? nextEntry?.type === "table"
              ? (newTableStructures[
                  `${nextEntry.database}|${nextEntry.table}`
                ] ?? null)
              : null
            : state.tableStructure,
          selectedTableInfo: hadSelectionInDroppedDb
            ? nextEntry?.type === "table"
              ? (newTableInfos[`${nextEntry.database}|${nextEntry.table}`] ??
                null)
              : null
            : state.selectedTableInfo,
          databaseInfo: hadSelectionInDroppedDb ? null : state.databaseInfo,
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
      // 数据库已删除，标签和列表是否刷新成功都要清理。
      useTableDataStore.getState().dropDatabaseCache(connId, database);
    });
  },

  editDatabase: async (
    connId: string,
    database: string,
    characterSet: string,
    collation: string
  ) => {
    const mutation = await mutateSchema(connId, database, () =>
      api.alterDatabaseCharset(connId, database, characterSet, collation)
    );
    if (!mutation) return;
  },

  renameDatabase: async (
    connId: string,
    oldName: string,
    newName: string,
    characterSet: string,
    collation: string
  ) => {
    // 提交结果未知时无法判断待提交修改应清除还是转到新库名。
    if (
      Object.keys(useTableUiStore.getState().submittingTableKeys).some(
        (key) => key.startsWith(`${connId}|${oldName}|`)
      )
    ) {
      throw new Error(`"${oldName}" 中有表正在提交修改，请等待完成后再重命名`);
    }
    const mutation = await mutateSchema(connId, undefined, () =>
      api.renameDatabase(connId, oldName, newName, characterSet, collation)
    );
    if (!mutation) return;
    await mutation.read(
      [["databases"]],
      () => api.listDatabases(connId),
      (databases) => {
        const { connectionStates, activeConnId } = get();
        const state = connectionStates[connId] ?? emptyConnState();
        const newTables = { ...state.tables };
        if (newTables[oldName]) {
          newTables[newName] = newTables[oldName];
          delete newTables[oldName];
        }
        const newExpandedKeys = state.expandedKeys.map((k) =>
          k === `db:${oldName}` ? `db:${newName}` : k
        );
        const oldPrefix = `${oldName}|`;
        const renameKeys = <T>(record: Record<string, T> | undefined) =>
          Object.fromEntries(
            Object.entries(record ?? {}).map(([key, value]) => [
              key.startsWith(oldPrefix)
                ? `${newName}|${key.slice(oldPrefix.length)}`
                : key,
              value,
            ])
          );
        const updated: ConnectionDatabaseState = {
          ...state,
          databases,
          tables: newTables,
          expandedKeys: newExpandedKeys,
          openTabs: (state.openTabs ?? []).map((entry) =>
            entry.type === "table" && entry.database === oldName
              ? { ...entry, database: newName }
              : entry
          ),
          sqlTabDatabases: Object.fromEntries(
            Object.entries(state.sqlTabDatabases ?? {}).map(([id, name]) => [
              id,
              name === oldName ? newName : name,
            ])
          ),
          tableStructures: renameKeys(state.tableStructures),
          tableInfos: renameKeys(state.tableInfos),
          selectedDatabase:
            state.selectedDatabase === oldName
              ? newName
              : state.selectedDatabase,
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
      // 库名已变更，标签和列表是否刷新成功都要迁移，不能把修改留在旧库名下。
      useTableDataStore
        .getState()
        .renameDatabaseCache(connId, oldName, newName);
    });
  },
});
