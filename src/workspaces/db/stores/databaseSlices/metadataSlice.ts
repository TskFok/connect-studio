// databaseStore 切片：库/表元数据加载、选中与打开表、刷新。
import type { ColumnInfo, TableInfo } from "../../types";
import * as api from "../../services/tauriCommands";
import {
  emptyConnState,
  type ConnectionDatabaseState,
  type OpenTabEntry,
} from "../databaseStoreState";
import {
  applyOpenTabDerivedState,
  syncCurrentView,
} from "../databaseStoreView";
import {
  getMetadataRequestGeneration,
  invalidateSqlCompletion,
} from "../../utils/sqlCompletionInvalidation";
import type { DatabaseSlice, DatabaseState } from "./types";
import {
  tableMetadataRequests,
  selectionRequests,
  beginSelection,
  loadingRequests,
  beginMetadataLoading,
  finishMetadataLoading,
  MetadataResource,
  MetadataRefreshRequiredError,
  createMetadataRead,
} from "./requests";

type MetadataSliceKeys =
  | "loadDatabases"
  | "loadTables"
  | "selectDatabase"
  | "selectTable"
  | "openTableTabs"
  | "ensureTableMetadata"
  | "openOrSwitchToTable"
  | "refresh";

export const createMetadataSlice: DatabaseSlice<MetadataSliceKeys> = (
  set,
  get
) => ({
  loadDatabases: async (connId: string, defaultDatabase?: string | null) => {
    const read = createMetadataRead(connId, undefined, [["databases"]]);
    const loading = beginMetadataLoading(connId, "treeLoading");
    let selectDefault = false;
    try {
      set({ treeLoading: true });
      await read.read(
        () => api.listDatabases(connId),
        (databases) => {
          set((s) => {
            const state = s.connectionStates[connId] ?? emptyConnState();
            const updated = { ...state, databases };
            return {
              connectionStates: { ...s.connectionStates, [connId]: updated },
              ...(s.activeConnId === connId ? syncCurrentView(updated) : {}),
            };
          });
          selectDefault =
            !!defaultDatabase && databases.includes(defaultDatabase);
        }
      );
      if (selectDefault && defaultDatabase && read.ownsAny()) {
        await get().selectDatabase(connId, defaultDatabase);
      }
    } catch (error) {
      if (!read.ownsAny()) return;
      if (error instanceof MetadataRefreshRequiredError) throw error;
      console.error("加载数据库列表失败:", error);
    } finally {
      finishMetadataLoading(connId, "treeLoading", loading);
    }
  },

  loadTables: async (connId: string, database: string) => {
    const read = createMetadataRead(connId, [database], [["tables", database]]);
    const loading = beginMetadataLoading(connId, "treeLoading");
    try {
      if (get().activeConnId === connId) set({ treeLoading: true });
      await read.read(
        () => api.listTables(connId, database),
        (tableList) => {
          set((current) => {
            const state = current.connectionStates[connId] ?? emptyConnState();
            const updated = {
              ...state,
              tables: { ...state.tables, [database]: tableList },
            };
            return {
              connectionStates: {
                ...current.connectionStates,
                [connId]: updated,
              },
              ...(current.activeConnId === connId
                ? syncCurrentView(updated)
                : {}),
            };
          });
        }
      );
    } catch (error) {
      if (!read.ownsAny()) return;
      if (error instanceof MetadataRefreshRequiredError) throw error;
      console.error("加载表列表失败:", error);
    } finally {
      finishMetadataLoading(connId, "treeLoading", loading);
    }
  },

  selectDatabase: async (connId: string, database: string) => {
    beginSelection(connId);
    // 先同步选择，再等待目录；迟到响应只补充目录，不回放选择快照。
    set((current) => {
      const state = current.connectionStates[connId] ?? emptyConnState();
      const updated: ConnectionDatabaseState = {
        ...state,
        selectedDatabase: database,
        selectedTable: null,
        tableStructure: null,
        selectedTableInfo: null,
        viewMode: "overview",
        expandedKeys: [...new Set([...state.expandedKeys, `db:${database}`])],
      };
      return {
        connectionStates: { ...current.connectionStates, [connId]: updated },
        ...(current.activeConnId === connId ? syncCurrentView(updated) : {}),
      };
    });
    if (!get().connectionStates[connId]?.tables[database]) {
      await get().loadTables(connId, database);
    }
  },

  selectTable: async (connId: string, database: string, table: string) => {
    await get().openOrSwitchToTable(connId, database, table);
  },

  openTableTabs: (connId, entries) => {
    beginSelection(connId);
    if (entries.length === 0) return;
    set((current) => {
      const state = current.connectionStates[connId] ?? emptyConnState();
      const openTabs = [...state.openTabs];
      const expandedKeys = new Set(state.expandedKeys);
      let activeTabIndex = state.activeTabIndex;
      for (const entry of entries) {
        const index = openTabs.findIndex(
          (tab) =>
            tab.type === "table" &&
            tab.database === entry.database &&
            tab.table === entry.table
        );
        if (index >= 0) {
          activeTabIndex = index;
        } else {
          openTabs.push({
            type: "table",
            database: entry.database,
            table: entry.table,
          });
          activeTabIndex = openTabs.length - 1;
        }
        // 未缓存的节点展开会触发树的 loadData；等激活表加载完再展开。
        if (state.tables[entry.database])
          expandedKeys.add(`db:${entry.database}`);
      }
      const updated: ConnectionDatabaseState = {
        ...state,
        openTabs,
        activeTabIndex,
        expandedKeys: [...expandedKeys],
        viewMode: "tab",
      };
      applyOpenTabDerivedState(updated);
      return {
        connectionStates: { ...current.connectionStates, [connId]: updated },
        ...(current.activeConnId === connId
          ? {
              ...syncCurrentView(updated),
              structureError: null,
              structureLoading: false,
            }
          : {}),
      };
    });
  },

  ensureTableMetadata: async (connId, database, table) => {
    const current = get();
    const state = current.connectionStates[connId];
    const entry = state?.openTabs[state.activeTabIndex];
    if (
      current.activeConnId !== connId ||
      state?.viewMode !== "tab" ||
      entry?.type !== "table" ||
      entry.database !== database ||
      entry.table !== table
    )
      return;
    const key = `${database}|${table}`;
    if (state.tableStructures[key] && state.tableInfos[key]) return;
    const generation = getMetadataRequestGeneration(connId, [database]);
    const pending = tableMetadataRequests.get(entry);
    if (pending?.generation === generation) return pending.promise;
    const needsTables =
      !state.tableInfos[key] &&
      !state.tables[database]?.some((item) => item.name === table);
    const read = createMetadataRead(
      connId,
      [database],
      [
        ["structure", database, table],
        ...(needsTables ? [["tables", database] as const] : []),
      ],
      () => !!get().connectionStates[connId]?.openTabs.includes(entry)
    );
    const isStillActive = () => {
      const latest = get();
      const connection = latest.connectionStates[connId];
      return (
        read.owns(["structure", database, table]) &&
        latest.activeConnId === connId &&
        connection?.viewMode === "tab" &&
        connection.openTabs[connection.activeTabIndex] === entry
      );
    };
    let structureRequest: object | undefined;
    const request = read.read(
      async (owns) => {
        let tableList = get().connectionStates[connId]?.tables[database];
        let loadedTableList: TableInfo[] | undefined;
        if (needsTables && owns(["tables", database])) {
          tableList = await api.listTables(connId, database);
          loadedTableList = tableList;
          if (!isStillActive()) return;
        }
        if (!owns(["structure", database, table])) return;
        const tableInfo =
          tableList?.find((item) => item.name === table) ??
          state.tableInfos[key];
        if (!tableInfo)
          throw new Error(`找不到表或视图 ${database}.${table}，请刷新后重试`);
        // 补读不能沿用上一代已缓存结构；缺失元数据的普通首次加载仍可复用缓存。
        let structure =
          generation === getMetadataRequestGeneration(connId, [database])
            ? state.tableStructures[key]
            : undefined;
        if (!structure) {
          structureRequest = beginMetadataLoading(connId, "structureLoading");
          structure = await api.getTableStructure(connId, database, table);
        }
        return { tableList, loadedTableList, tableInfo, structure };
      },
      (result, owns) => {
        if (!result || !owns(["structure", database, table])) return;
        const { tableList, loadedTableList, tableInfo, structure } = result;
        set((latest) => {
          const connection = latest.connectionStates[connId];
          if (!connection?.openTabs.includes(entry)) return latest;
          const listUnchanged =
            connection.tables[database] === state.tables[database];
          const mayApplyTables = owns(["tables", database]) && listUnchanged;
          const currentTableList = mayApplyTables
            ? (loadedTableList ?? connection.tables[database])
            : connection.tables[database];
          const currentTableInfo = currentTableList?.find(
            (item) => item.name === table
          );
          if (currentTableList && !currentTableInfo)
            throw new Error(
              `找不到表或视图 ${database}.${table}，请刷新后重试`
            );
          const updated: ConnectionDatabaseState = {
            ...connection,
            expandedKeys:
              isStillActive() && tableList
                ? [...new Set([...connection.expandedKeys, `db:${database}`])]
                : connection.expandedKeys,
            tables:
              loadedTableList && mayApplyTables
                ? { ...connection.tables, [database]: loadedTableList }
                : connection.tables,
            tableStructures: {
              ...connection.tableStructures,
              [key]:
                connection.tableStructures[key] !== state.tableStructures[key]
                  ? (connection.tableStructures[key] ?? structure)
                  : structure,
            },
            tableInfos: {
              ...connection.tableInfos,
              [key]:
                currentTableInfo ?? connection.tableInfos[key] ?? tableInfo,
            },
          };
          applyOpenTabDerivedState(updated);
          return {
            connectionStates: { ...latest.connectionStates, [connId]: updated },
            ...(latest.activeConnId === connId ? syncCurrentView(updated) : {}),
            ...(isStillActive() ? { structureError: null } : {}),
          };
        });
      }
    );
    const pendingEntry = { generation, promise: request };
    tableMetadataRequests.set(entry, pendingEntry);
    try {
      await request;
    } finally {
      if (structureRequest)
        finishMetadataLoading(connId, "structureLoading", structureRequest);
      if (tableMetadataRequests.get(entry) === pendingEntry)
        tableMetadataRequests.delete(entry);
    }
  },

  openOrSwitchToTable: async (
    connId: string,
    database: string,
    table: string
  ) => {
    const selection = beginSelection(connId);
    let read: ReturnType<typeof createMetadataRead> | undefined;
    const isCurrent = () => read?.ownsAny() ?? false;
    let structureRequest: object | undefined;
    try {
      let { connectionStates, activeConnId } = get();
      let state = connectionStates[connId] ?? emptyConnState();
      const key = `${database}|${table}`;
      const openTabs = state.openTabs ?? [];

      const existingIdx = openTabs.findIndex(
        (e) =>
          e.type === "table" && e.database === database && e.table === table
      );

      if (existingIdx >= 0) {
        const updated: ConnectionDatabaseState = {
          ...state,
          activeTabIndex: existingIdx,
          viewMode: "tab",
        };
        const derived = applyOpenTabDerivedState(updated);
        const newStates = { ...connectionStates, [connId]: updated };
        const res: Partial<DatabaseState> = {
          connectionStates: newStates,
          openTabs: updated.openTabs,
          activeTabIndex: updated.activeTabIndex,
          openTables: derived.openTables ?? [],
          activeTableTabIndex: derived.activeTableTabIndex ?? 0,
          selectedDatabase: updated.selectedDatabase,
          selectedTable: updated.selectedTable,
          tableStructure: updated.tableStructure,
          selectedTableInfo: updated.selectedTableInfo,
          viewMode: "tab",
        };
        if (activeConnId === connId) {
          Object.assign(res, syncCurrentView(updated));
        }
        set(activeConnId === connId ? res : { connectionStates: newStates });
        return;
      }

      read = createMetadataRead(
        connId,
        [database],
        [["structure", database, table]],
        () => selectionRequests.get(connId) === selection
      );
      structureRequest = beginMetadataLoading(connId, "structureLoading");
      set({ structureLoading: true, structureError: null });

      const tableInfo =
        state.tables[database]?.find((t) => t.name === table) ?? null;
      await read.read(
        () => api.getTableStructure(connId, database, table),
        (structure) => {
          ({ connectionStates, activeConnId } = get());
          state = connectionStates[connId] ?? emptyConnState();

          const newEntry: OpenTabEntry = { type: "table", database, table };
          const newOpenTabs = [...(state.openTabs ?? []), newEntry];
          const newIdx = newOpenTabs.length - 1;
          const newTableStructures = {
            ...(state.tableStructures ?? {}),
            [key]: structure,
          };
          const newTableInfos = {
            ...(state.tableInfos ?? {}),
            [key]: tableInfo ?? {
              name: table,
              table_type: "TABLE",
              engine: null,
              rows: null,
              data_length: null,
              index_length: null,
              comment: "",
            },
          };
          const derivedOpenTables = newOpenTabs
            .filter(
              (t): t is { type: "table"; database: string; table: string } =>
                t.type === "table"
            )
            .map((t) => ({ database: t.database, table: t.table }));

          const updated: ConnectionDatabaseState = {
            ...state,
            openTabs: newOpenTabs,
            activeTabIndex: newIdx,
            openTables: derivedOpenTables,
            activeTableTabIndex: derivedOpenTables.length - 1,
            tableStructures: newTableStructures,
            tableInfos: newTableInfos,
            selectedDatabase: database,
            selectedTable: table,
            tableStructure: structure,
            selectedTableInfo: tableInfo,
            viewMode: "tab",
          };
          const derived = applyOpenTabDerivedState(updated);

          const newStates = { ...connectionStates, [connId]: updated };
          const res: Partial<DatabaseState> = {
            connectionStates: newStates,
            openTabs: newOpenTabs,
            activeTabIndex: newIdx,
            openTables: derived.openTables ?? updated.openTables,
            activeTableTabIndex: derived.activeTableTabIndex ?? newIdx,
            viewMode: "tab",
          };
          if (activeConnId === connId) {
            Object.assign(res, syncCurrentView(updated));
          }
          set(activeConnId === connId ? res : { connectionStates: newStates });
        }
      );
    } catch (e) {
      if (!isCurrent()) return;
      const msg = String(e);
      console.error("加载表结构失败:", msg);
      const { connectionStates, activeConnId } = get();
      const state = connectionStates[connId] ?? emptyConnState();
      const tableInfo =
        state.tables[database]?.find((t) => t.name === table) ?? null;
      const key = `${database}|${table}`;
      const newEntry: OpenTabEntry = { type: "table", database, table };
      const newOpenTabs = [...(state.openTabs ?? []), newEntry];
      const newIdx = newOpenTabs.length - 1;
      const newTableInfos = {
        ...state.tableInfos,
        [key]: tableInfo ?? {
          name: table,
          table_type: "TABLE",
          engine: null,
          rows: null,
          data_length: null,
          index_length: null,
          comment: "",
        },
      };
      const derivedOpenTables = newOpenTabs
        .filter(
          (t): t is { type: "table"; database: string; table: string } =>
            t.type === "table"
        )
        .map((t) => ({ database: t.database, table: t.table }));
      const updated: ConnectionDatabaseState = {
        ...state,
        openTabs: newOpenTabs,
        activeTabIndex: newIdx,
        openTables: derivedOpenTables,
        activeTableTabIndex: derivedOpenTables.length - 1,
        tableInfos: newTableInfos,
        selectedDatabase: database,
        selectedTable: table,
        tableStructure: null,
        selectedTableInfo: tableInfo,
        viewMode: "tab",
      };
      const newStates = { ...connectionStates, [connId]: updated };
      const res: Partial<DatabaseState> = {
        connectionStates: newStates,
        structureError: msg,
        openTabs: newOpenTabs,
        activeTabIndex: newIdx,
        viewMode: "tab",
      };
      if (activeConnId === connId) {
        Object.assign(res, syncCurrentView(updated));
      }
      set(activeConnId === connId ? res : { connectionStates: newStates });
    } finally {
      if (structureRequest)
        finishMetadataLoading(connId, "structureLoading", structureRequest);
    }
  },

  refresh: async (connId: string) => {
    invalidateSqlCompletion({ connId, reason: "refresh" });
    const state = get().connectionStates[connId] ?? emptyConnState();
    const { selectedDatabase, selectedTable } = state;
    const catalogDatabases = [
      ...new Set([
        ...Object.keys(state.tables),
        ...(selectedDatabase ? [selectedDatabase] : []),
      ]),
    ];
    const selectedEntry = state.openTabs[state.activeTabIndex];
    const selection = selectionRequests.get(connId);
    const sameSelection = () => {
      const latest = get().connectionStates[connId];
      return (
        latest?.selectedDatabase === selectedDatabase &&
        latest?.selectedTable === selectedTable &&
        latest?.openTabs[latest.activeTabIndex] === selectedEntry &&
        selectionRequests.get(connId) === selection
      );
    };
    const resources: MetadataResource[] = [
      ["databases"],
      ...catalogDatabases.map(
        (database): MetadataResource => ["tables", database]
      ),
      ...(selectedDatabase && selectedTable
        ? [["structure", selectedDatabase, selectedTable] as const]
        : []),
    ];
    const read = createMetadataRead(
      connId,
      undefined,
      resources,
      (resource) => resource[0] !== "structure" || sameSelection()
    );
    const treeRequest = beginMetadataLoading(connId, "treeLoading");
    let structureRequest: object | undefined;
    if (get().activeConnId === connId) set({ treeLoading: true });
    try {
      // 等后端缓存失效后开始读取；后续 DDL 只触发有限补读，不重复失效或执行 DDL。
      await api.invalidateTableMetadataCache(connId);
      await read.read(
        async (owns) => {
          const databases = owns(["databases"])
            ? await api.listDatabases(connId)
            : (get().connectionStates[connId]?.databases ?? []);
          if (!read.ownsAny()) return;
          const available = new Set(databases);
          const databasesToRefresh = catalogDatabases.filter(
            (database) => available.has(database) && owns(["tables", database])
          );
          const entries = await api.listTablesBatch(connId, databasesToRefresh);
          if (!read.ownsAny()) return;
          let structure: ColumnInfo[] | undefined;
          if (
            selectedDatabase &&
            selectedTable &&
            available.has(selectedDatabase) &&
            owns(["structure", selectedDatabase, selectedTable])
          ) {
            structureRequest = beginMetadataLoading(connId, "structureLoading");
            if (get().activeConnId === connId)
              set({ structureLoading: true, structureError: null });
            structure = await api.getTableStructure(
              connId,
              selectedDatabase,
              selectedTable
            );
          }
          return { databases, entries, structure, available };
        },
        (result, owns) => {
          if (!result) return;
          const { databases, entries, structure, available } = result;
          set((current) => {
            const latest = current.connectionStates[connId] ?? emptyConnState();
            const tables = Object.fromEntries(
              Object.entries(latest.tables).filter(
                ([database]) =>
                  !owns(["tables", database]) || available.has(database)
              )
            );
            for (const entry of entries) {
              if (
                owns(["tables", entry.database]) &&
                latest.tables[entry.database] === state.tables[entry.database]
              ) {
                tables[entry.database] = entry.tables;
              }
            }
            const updated = {
              ...latest,
              databases: owns(["databases"]) ? databases : latest.databases,
              tables,
            };
            if (
              structure &&
              selectedDatabase &&
              selectedTable &&
              owns(["structure", selectedDatabase, selectedTable]) &&
              loadingRequests.structureLoading.get(connId) === structureRequest
            ) {
              const info =
                tables[selectedDatabase]?.find(
                  (table) => table.name === selectedTable
                ) ?? null;
              const key = `${selectedDatabase}|${selectedTable}`;
              updated.tableStructure = structure;
              updated.selectedTableInfo = info;
              updated.tableStructures = {
                ...latest.tableStructures,
                [key]: structure,
              };
              updated.tableInfos = {
                ...latest.tableInfos,
                ...(info ? { [key]: info } : {}),
              };
            }
            return {
              connectionStates: {
                ...current.connectionStates,
                [connId]: updated,
              },
              ...(current.activeConnId === connId
                ? syncCurrentView(updated)
                : {}),
            };
          });
        }
      );
    } catch (error) {
      if (!read.ownsAny()) return;
      if (error instanceof MetadataRefreshRequiredError) throw error;
      console.error("刷新失败:", error);
    } finally {
      finishMetadataLoading(connId, "treeLoading", treeRequest);
      if (structureRequest)
        finishMetadataLoading(connId, "structureLoading", structureRequest);
    }
  },
});
