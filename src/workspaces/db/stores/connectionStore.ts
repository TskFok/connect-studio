import { create } from "zustand";
import type {
  ActiveConnection,
  ConnectionConfig,
  ConnectionGroup,
} from "../types";
import * as api from "../services/tauriCommands";
import { useDatabaseStore } from "./databaseStore";
import { discardMetadataResources } from "./databaseSlices/requests";
import { useTableDataStore } from "./tableDataStore";
import { invalidateSqlCompletion } from "../utils/sqlCompletionInvalidation";
import {
  connectionSettingsKey,
  normalizeConnectionConfig,
  sameConnectionSettings,
  sameConnectionTarget,
} from "../utils/connectionConfig";

/**
 * 查找配置对应的已建立连接：同一份已保存配置只对应一个连接，设置是否变化由调用方处理；
 * 任一方未保存时，按连接设置判断。
 */
function findExistingConnection(
  connections: Record<string, ActiveConnection>,
  config: ConnectionConfig
): ActiveConnection | undefined {
  return Object.values(connections).find((conn) =>
    conn.config.id && config.id
      ? conn.config.id === config.id
      : sameConnectionSettings(conn.config, config) &&
        (conn.config.skip_dangerous_sql_confirm === true) ===
          (config.skip_dangerous_sql_confirm === true)
  );
}

/** 该连接下有未提交单元格编辑的表，形如 `库名.表名`。 */
function tablesWithPendingChanges(connId: string): string[] {
  const prefix = `${connId}|`;
  return Object.entries(useTableDataStore.getState().pendingChangesCache)
    .filter(
      ([key, changes]) =>
        key.startsWith(prefix) && Object.keys(changes).length > 0
    )
    .map(([key]) => key.slice(prefix.length).replace("|", "."));
}

/** 同一配置的连接请求依次执行，后一个能复用前一个建立的连接。 */
const connectQueue = new Map<string, Promise<void>>();

interface ConnectionState {
  /** 已保存的连接列表 */
  savedConnections: ConnectionConfig[];
  /** 连接分组列表 */
  connectionGroups: ConnectionGroup[];
  /** 所有已建立的连接 (connId -> 连接) */
  activeConnections: Record<string, ActiveConnection>;
  /** 当前激活的 connId */
  activeConnId: string | null;
  /** 当前活跃的连接（派生：activeConnections[activeConnId]） */
  activeConnection: ActiveConnection | null;
  /** 是否正在加载 */
  loading: boolean;
  /** 错误信息 */
  error: string | null;
  /** 错误所属的活动连接；建连、保存等与活动连接无关的错误为 null */
  errorConnId: string | null;
  /** 开始建立连接（含重连）的次数，用于判断之前的报错是否已过时 */
  connectAttempt: number;
  /** 是否显示连接表单 */
  showConnectionForm: boolean;
  /** 正在编辑的连接 (null 表示新建) */
  editingConnection: ConnectionConfig | null;

  // Actions
  /** 加载已保存的连接 */
  loadSavedConnections: () => Promise<void>;
  reloadSavedConnectionCatalog: () => Promise<void>;
  /**
   * 保存连接配置，返回是否成功。已建立的连接只同步名称等不影响后端的字段，
   * 连接参数的变化要等 `connect` 重连后才生效。
   */
  saveConnection: (config: ConnectionConfig) => Promise<boolean>;
  /** 删除已保存的连接 */
  deleteSavedConnection: (id: string) => Promise<void>;
  /** 按指定顺序重新排列连接 */
  reorderConnections: (ids: string[]) => Promise<void>;
  /** 加载连接分组 */
  loadConnectionGroups: () => Promise<void>;
  /** 创建连接分组 */
  createConnectionGroup: (name: string) => Promise<void>;
  /** 重命名连接分组 */
  renameConnectionGroup: (id: string, name: string) => Promise<void>;
  /** 删除连接分组；组内连接回到未分组 */
  deleteConnectionGroup: (id: string) => Promise<void>;
  /** 设置连接分组折叠状态 */
  setConnectionGroupCollapsed: (
    id: string,
    collapsed: boolean
  ) => Promise<void>;
  /** 按指定顺序重新排列连接分组 */
  reorderConnectionGroups: (ids: string[]) => Promise<void>;
  /** 移动连接到分组并保存新的全局顺序 */
  moveConnectionToGroup: (
    connectionId: string,
    groupId: string | null,
    orderedIds: string[]
  ) => Promise<void>;
  /** 测试连接 */
  testConnection: (
    config: ConnectionConfig
  ) => Promise<{ success: boolean; message: string }>;
  /** 建立连接；已存在则切换过去，连接设置有变化时先原地重连 */
  connect: (config: ConnectionConfig) => Promise<void>;
  /** 断开连接（不传 connId 时断开当前激活连接） */
  disconnect: (connId?: string) => Promise<void>;
  /**
   * 强制清理连接：用于底层连接已被对端 / 系统休眠 / 网络切换掐断的场景，
   * 前端无脑清掉活跃连接状态，并尽力让后端释放底层资源（不抛错）。
   * 与 `disconnect` 的区别：不会因为后端断开报错而残留状态；不会设置 `error`。
   */
  forceCleanupConnection: (connId: string) => Promise<void>;
  /** 切换到指定连接（不断开） */
  switchActive: (connId: string) => void;
  /** 显示新建连接表单 */
  showNewConnectionForm: () => void;
  /** 显示编辑连接表单（根据 id 获取解密后的配置） */
  showEditConnectionForm: (id: string) => Promise<void>;
  /** 隐藏连接表单 */
  hideConnectionForm: () => void;
  /** 清除错误 */
  clearError: () => void;
}

function syncActiveConnection(
  connections: Record<string, ActiveConnection>,
  activeId: string | null
): ActiveConnection | null {
  if (!activeId) return null;
  return connections[activeId] ?? null;
}

export const useConnectionStore = create<ConnectionState>((set, get) => {
  /** 根据 get_session_info 写入 grant_write_capable，供只读账号 UI 灰显 */
  const patchSessionGrantWriteCapable = async (connId: string) => {
    const conn = get().activeConnections[connId];
    if (!conn) return;
    try {
      const info = await api.getSessionInfoCached(
        connId,
        conn.config.database ?? null
      );
      const sessionGrantWriteCapable = info.grant_write_capable;
      set((state) => {
        const c = state.activeConnections[connId];
        if (!c) return state;
        const updated: ActiveConnection = { ...c, sessionGrantWriteCapable };
        return {
          activeConnections: { ...state.activeConnections, [connId]: updated },
          activeConnection:
            state.activeConnId === connId ? updated : state.activeConnection,
        };
      });
    } catch {
      /* 拉取失败时不写入，避免误判为只读 */
    }
  };

  const fail = (error: unknown, connId: string | null = null) =>
    set({ error: String(error), errorConnId: connId, loading: false });

  const activate = (connId: string) => {
    set((state) => ({
      activeConnId: connId,
      activeConnection: syncActiveConnection(state.activeConnections, connId),
    }));
    useDatabaseStore.getState().switchToConnection(connId);
  };

  /** 后端连接已释放：基于最新状态移除，保留等待期间建立的其他连接。 */
  const dropConnection = (connId: string) => {
    api.invalidateSessionInfoCache(connId);
    const { activeConnections, activeConnId } = get();
    if (!activeConnections[connId]) return;
    const remaining = { ...activeConnections };
    delete remaining[connId];
    const nextActiveId =
      activeConnId === connId
        ? (Object.keys(remaining)[0] ?? null)
        : activeConnId;
    set({
      activeConnections: remaining,
      activeConnId: nextActiveId,
      activeConnection: syncActiveConnection(remaining, nextActiveId),
    });
    useDatabaseStore.getState().removeConnectionState(connId);
    useTableDataStore.getState().removeConnectionCache(connId);
    if (nextActiveId) {
      useDatabaseStore.getState().switchToConnection(nextActiveId);
    }
  };

  const setConnectionConfig = (connId: string, config: ConnectionConfig) =>
    set((state) => {
      const conn = state.activeConnections[connId];
      if (!conn) return state;
      const activeConnections = {
        ...state.activeConnections,
        [connId]: { ...conn, config },
      };
      return {
        activeConnections,
        activeConnection: syncActiveConnection(
          activeConnections,
          state.activeConnId
        ),
      };
    });

  /**
   * 换库后旧行和旧主键都不能再用于编辑，全部丢弃：当前表随即重新加载，其他表切换过去时加载。
   */
  const discardTables = (connId: string) => {
    useTableDataStore.getState().removeConnectionCache(connId);
    const { tableStructures = {} } =
      useDatabaseStore.getState().connectionStates[connId] ?? {};
    discardMetadataResources(
      connId,
      Object.keys(tableStructures).map((key) => {
        const [database, ...table] = key.split("|");
        return ["structure", database, table.join("|")] as const;
      })
    );
  };

  /** 同一个库可能换了用户或会话设置：已加载的表数据保留，但标记为过期。 */
  const markTablesStale = (connId: string) => {
    const tableData = useTableDataStore.getState();
    const prefix = `${connId}|`;
    const tableKeys = new Set([
      ...Object.keys(tableData.tableDataCache),
      ...Object.keys(tableData.pendingChangesCache),
      ...(tableData.activeTableKey ? [tableData.activeTableKey] : []),
    ]);
    for (const key of tableKeys) {
      if (!key.startsWith(prefix)) continue;
      const [database, ...table] = key.slice(prefix.length).split("|");
      tableData.markTableDataStale(connId, database, table.join("|"));
    }
  };

  const refreshReconnected = (connId: string, sameTarget: boolean) => {
    invalidateSqlCompletion({ connId, reason: "disconnect" });
    if (sameTarget) markTablesStale(connId);
    else discardTables(connId);
    void useDatabaseStore
      .getState()
      .refresh(connId)
      .catch((error) => fail(error, connId));
  };

  /**
   * 用新设置原地重连。连接 ID 不变，草稿和待提交编辑随之保留；失败时原连接继续可用。
   * 新设置指向另一个库且有待提交编辑时不重连，由用户先提交或撤销。
   */
  const reconnect = async (
    { connId, config: previous }: ActiveConnection,
    config: ConnectionConfig
  ): Promise<boolean> => {
    // 待提交编辑只按主键定位行，换库后提交会改到另一个库中主键相同的行。
    const sameTarget = sameConnectionTarget(previous, config);
    if (!sameTarget) {
      const tables = tablesWithPendingChanges(connId);
      if (tables.length > 0) {
        fail(
          `新设置已保存，但未重新连接：“${config.name}”将指向另一个数据库，而 ${tables.join("、")} 有未提交的编辑。请先提交或撤销，再编辑该连接并点击“保存并连接”`
        );
        return false;
      }
    }
    try {
      await api.reconnect(connId, config);
    } catch (e) {
      // 等待期间用户已断开该连接时，后端会拒绝切换，无需再报错。
      if (get().activeConnections[connId]) {
        fail(`重新连接失败，未切换到新设置：${String(e)}`);
      }
      return false;
    }
    api.invalidateSessionInfoCache(connId);
    if (!get().activeConnections[connId]) return false;
    setConnectionConfig(connId, config);
    void patchSessionGrantWriteCapable(connId);
    const onlyReadOnlyChanged = sameConnectionSettings(
      { ...previous, read_only: config.read_only },
      config
    );
    if (!onlyReadOnlyChanged) refreshReconnected(connId, sameTarget);
    return true;
  };

  const openConnection = async (requested: ConnectionConfig) => {
    try {
      set((state) => ({
        loading: true,
        error: null,
        connectAttempt: state.connectAttempt + 1,
      }));
      const config = normalizeConnectionConfig(
        requested.id
          ? await api.getDecryptedConnection(requested.id)
          : requested
      );

      const existing = findExistingConnection(get().activeConnections, config);
      if (existing) {
        const { connId } = existing;
        if (!sameConnectionSettings(existing.config, config)) {
          if (!(await reconnect(existing, config))) {
            set({ loading: false });
            return;
          }
        } else {
          if (config.id) setConnectionConfig(connId, config);
          if (existing.sessionGrantWriteCapable === undefined) {
            void patchSessionGrantWriteCapable(connId);
          }
        }
        set({ loading: false, showConnectionForm: false });
        activate(connId);
        return;
      }

      const connId = await api.connect(config);
      let sessionGrantWriteCapable: boolean | undefined;
      try {
        const info = await api.getSessionInfoCached(
          connId,
          config.database ?? null
        );
        sessionGrantWriteCapable = info.grant_write_capable;
      } catch {
        sessionGrantWriteCapable = undefined;
      }
      set((state) => ({
        activeConnections: {
          ...state.activeConnections,
          [connId]: { connId, config, sessionGrantWriteCapable },
        },
        loading: false,
        showConnectionForm: false,
      }));
      activate(connId);
    } catch (e) {
      fail(e);
    }
  };

  return {
    savedConnections: [],
    connectionGroups: [],
    activeConnections: {},
    activeConnId: null,
    activeConnection: null,
    loading: false,
    error: null,
    errorConnId: null,
    connectAttempt: 0,
    showConnectionForm: false,
    editingConnection: null,

    loadSavedConnections: async () => {
      try {
        set({ loading: true, error: null });
        const connections = (await api.listSavedConnections()).map(
          normalizeConnectionConfig
        );
        set({ savedConnections: connections, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    saveConnection: async (config: ConnectionConfig) => {
      const configToSave = normalizeConnectionConfig(config);
      try {
        set({ loading: true, error: null });
        await api.saveConnection(configToSave);
        const connections = (await api.listSavedConnections()).map(
          normalizeConnectionConfig
        );
        set({
          savedConnections: connections,
          loading: false,
          showConnectionForm: false,
          editingConnection: null,
        });
      } catch (e) {
        fail(e);
        return false;
      }

      const conn = configToSave.id
        ? Object.values(get().activeConnections).find(
            ({ config: current }) => current.id === configToSave.id
          )
        : undefined;
      if (!conn) return true;

      const { connId } = conn;
      const savedConfig = get().savedConnections.find(
        ({ id }) => id === configToSave.id
      );
      const { group_id: requestedGroupId, ...settings } = configToSave;
      const groupId = savedConfig
        ? savedConfig.group_id
        : (requestedGroupId ?? conn.config.group_id);
      const { group_id: _previousGroupId, ...effective } = conn.config;
      setConnectionConfig(connId, {
        // 连接设置有变化时后端仍是旧连接，只更新不影响后端的字段。
        ...(sameConnectionSettings(conn.config, configToSave)
          ? settings
          : {
              ...effective,
              name: settings.name,
              skip_dangerous_sql_confirm: settings.skip_dangerous_sql_confirm,
            }),
        ...(groupId != null ? { group_id: groupId } : {}),
      });

      // 编辑当前连接时选中新的默认数据库
      if (configToSave.database && get().activeConnId === connId) {
        const { connectionStates, selectDatabase } =
          useDatabaseStore.getState();
        if (
          connectionStates[connId]?.databases.includes(configToSave.database)
        ) {
          try {
            await selectDatabase(connId, configToSave.database);
          } catch (e) {
            fail(e, connId);
          }
        }
      }
      return true;
    },

    deleteSavedConnection: async (id: string) => {
      set({ loading: true, error: null });
      const connId = Object.values(get().activeConnections).find(
        ({ config }) => config.id === id
      )?.connId;
      if (connId) {
        try {
          invalidateSqlCompletion({ connId, reason: "disconnect" });
          await api.disconnect(connId);
          dropConnection(connId);
        } catch (e) {
          fail(e, connId);
          return;
        }
      }

      try {
        await api.deleteSavedConnection(id);
        const connections = (await api.listSavedConnections()).map(
          normalizeConnectionConfig
        );
        set({ savedConnections: connections, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    reorderConnections: async (ids: string[]) => {
      try {
        set({ loading: true, error: null });
        await api.reorderConnections(ids);
        const connections = (await api.listSavedConnections()).map(
          normalizeConnectionConfig
        );
        set({ savedConnections: connections, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    reloadSavedConnectionCatalog: async () => {
      const [connectionGroups, connections] = await Promise.all([
        api.listConnectionGroups(), api.listSavedConnections(),
      ]);
      set({ connectionGroups, savedConnections: connections.map(normalizeConnectionConfig), error: null });
    },

    loadConnectionGroups: async () => {
      try {
        set({ loading: true, error: null });
        const groups = await api.listConnectionGroups();
        set({ connectionGroups: groups, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    createConnectionGroup: async (name: string) => {
      try {
        set({ loading: true, error: null });
        await api.createConnectionGroup(name);
        const groups = await api.listConnectionGroups();
        set({ connectionGroups: groups, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    renameConnectionGroup: async (id: string, name: string) => {
      try {
        set({ loading: true, error: null });
        await api.renameConnectionGroup(id, name);
        const groups = await api.listConnectionGroups();
        set({ connectionGroups: groups, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    deleteConnectionGroup: async (id: string) => {
      try {
        set({ loading: true, error: null });
        await api.deleteConnectionGroup(id);
        const [groups, rawConnections] = await Promise.all([
          api.listConnectionGroups(),
          api.listSavedConnections(),
        ]);
        const connections = rawConnections.map(normalizeConnectionConfig);
        set({
          connectionGroups: groups,
          savedConnections: connections,
          loading: false,
        });
      } catch (e) {
        fail(e);
      }
    },

    setConnectionGroupCollapsed: async (id: string, collapsed: boolean) => {
      try {
        set({ loading: true, error: null });
        await api.setConnectionGroupCollapsed(id, collapsed);
        const groups = await api.listConnectionGroups();
        set({ connectionGroups: groups, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    reorderConnectionGroups: async (ids: string[]) => {
      try {
        set({ loading: true, error: null });
        await api.reorderConnectionGroups(ids);
        const groups = await api.listConnectionGroups();
        set({ connectionGroups: groups, loading: false });
      } catch (e) {
        fail(e);
      }
    },

    moveConnectionToGroup: async (
      connectionId: string,
      groupId: string | null,
      orderedIds: string[]
    ) => {
      try {
        set({ loading: true, error: null });
        await api.moveConnectionToGroup(connectionId, groupId, orderedIds);
        const connections = (await api.listSavedConnections()).map(
          normalizeConnectionConfig
        );
        set({ savedConnections: connections, loading: false });
      } catch (e) {
        fail(e);
        try {
          const [groups, rawConnections] = await Promise.all([
            api.listConnectionGroups(),
            api.listSavedConnections(),
          ]);
          const connections = rawConnections.map(normalizeConnectionConfig);
          set({ connectionGroups: groups, savedConnections: connections });
        } catch {
          /* keep original error */
        }
      }
    },

    testConnection: async (config: ConnectionConfig) => {
      try {
        const result = await api.testConnection(
          normalizeConnectionConfig(config)
        );
        return { success: result.success, message: result.message };
      } catch (e) {
        return { success: false, message: String(e) };
      }
    },

    connect: async (config: ConnectionConfig) => {
      const key = config.id ?? connectionSettingsKey(config);
      const previous = connectQueue.get(key);
      const request = previous
        ? previous.then(() => openConnection(config))
        : openConnection(config);
      connectQueue.set(key, request);
      await request;
      if (connectQueue.get(key) === request) connectQueue.delete(key);
    },

    disconnect: async (connId?: string) => {
      const toDisconnect = connId ?? get().activeConnId;
      if (!toDisconnect || !get().activeConnections[toDisconnect]) return;

      try {
        set({ loading: true, error: null });
        invalidateSqlCompletion({ connId: toDisconnect, reason: "disconnect" });
        await api.disconnect(toDisconnect);
        dropConnection(toDisconnect);
        set({ loading: false });
      } catch (e) {
        fail(e, toDisconnect);
      }
    },

    forceCleanupConnection: async (connId: string) => {
      if (!get().activeConnections[connId]) return;

      invalidateSqlCompletion({ connId, reason: "disconnect" });
      // 后端尽力释放底层资源（隧道 / 连接池），即便失败也不影响前端清理。
      try {
        await api.forceDisconnect(connId);
      } catch {
        /* ignore */
      }
      dropConnection(connId);
    },

    switchActive: (connId: string) => {
      const conn = get().activeConnections[connId];
      if (!conn) return;
      if (conn.sessionGrantWriteCapable === undefined) {
        void patchSessionGrantWriteCapable(connId);
      }
      activate(connId);
    },

    showNewConnectionForm: () => {
      set({ showConnectionForm: true, editingConnection: null });
    },

    showEditConnectionForm: async (id: string) => {
      try {
        set({ loading: true, error: null });
        const config = normalizeConnectionConfig(
          await api.getDecryptedConnection(id)
        );
        set({
          showConnectionForm: true,
          editingConnection: config,
          loading: false,
        });
      } catch (e) {
        fail(e);
      }
    },

    hideConnectionForm: () => {
      set({ showConnectionForm: false, editingConnection: null });
    },

    clearError: () => {
      set({ error: null, errorConnId: null });
    },
  };
});
