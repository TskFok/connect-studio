// 按表保存的界面状态：未提交的编辑、提交锁定、行勾选与滚动位置。
// 与结果缓存的生命周期不同：结果页可随时回收并重新读取，未提交的编辑不能丢。
// 表关闭、删除、改名或断线时由 tableDataStore 统一调用这里的清理方法。
import { create } from "zustand";
import { omitKey, omitPrefix, tableKey } from "./tableDataSlices/keys";

/** 单表数据区域的纵向和横向滚动偏移 */
export interface TableScrollPosition {
  top: number;
  left: number;
}

/** 一条待提交的单元格修改记录 */
export interface PendingChange {
  /** 数据行索引，仅用于提交确认弹窗展示 */
  rowKey: number;
  /** 列名 */
  colName: string;
  /** 原始值 */
  oldValue: unknown;
  /** 新值 */
  newValue: unknown;
  /** 该行的主键值 */
  primaryKeys: Record<string, unknown>;
}

type PendingChanges = Record<string, PendingChange>;

/** 各缓存的 key 均为 connId|database|table。 */
export interface TableUiState {
  /** 按表缓存的待提交修改 */
  pendingChangesCache: Record<string, PendingChanges>;
  /**
   * 正在提交待提交修改的表。请求发出后无法撤回，期间忽略对该表待提交项的增删改，
   * 使显示的内容与已发出的请求一致；切表或关闭标签后仍保留到请求结束。
   * 值标识持有锁定的那次提交，迟到的旧请求据此不会解除后来的锁定。
   */
  submittingTableKeys: Record<string, symbol>;
  /** 按表缓存的行勾选 key，避免组件重挂载后丢失 */
  rowSelectionCache: Record<string, string[]>;
  /** 按表缓存的滚动位置，避免切换表后回到顶部 */
  scrollPositionCache: Record<string, TableScrollPosition>;

  /** 设置指定表的一条待提交修改（该表提交期间忽略，下面两个方法同理） */
  setPendingChange: (
    connId: string,
    database: string,
    table: string,
    changeKey: string,
    change: PendingChange
  ) => void;
  /** 移除指定表的一条待提交修改 */
  removePendingChange: (
    connId: string,
    database: string,
    table: string,
    changeKey: string
  ) => void;
  /** 清空指定表的待提交修改 */
  clearPendingChanges: (
    connId: string,
    database: string,
    table: string
  ) => void;
  /** 获取指定表的待提交修改 Map */
  getPendingChangesForTable: (
    connId: string,
    database: string,
    table: string
  ) => Map<string, PendingChange>;
  /** 更新指定表的行勾选缓存 */
  setRowSelection: (
    connId: string,
    database: string,
    table: string,
    rowKeys: string[]
  ) => void;
  /** 清空指定表的行勾选缓存 */
  clearRowSelection: (connId: string, database: string, table: string) => void;
  /** 更新指定表的滚动位置 */
  setScrollPosition: (
    connId: string,
    database: string,
    table: string,
    position: TableScrollPosition
  ) => void;

  /** 锁定该表的待提交修改，返回解除方法。 */
  lockPendingChanges: (key: string) => () => void;
  /** 关闭标签：清除该表的界面状态；正在提交的修改保留到请求结束，失败时才能重试。 */
  closeTable: (key: string) => void;
  /** 该表的行已全部失效：清除勾选；discardChanges 时一并丢弃待提交修改（无论是否正在提交）。 */
  invalidateRows: (key: string, options?: { discardChanges: boolean }) => void;
  /** 清除某个连接或数据库下所有表的界面状态，不解除提交锁定。 */
  closeTablesByPrefix: (prefix: string) => void;
  /** 解除某个连接下所有表的提交锁定。 */
  unlockByPrefix: (prefix: string) => void;
  /** 按新的表标识放回待提交修改，用于表或数据库改名。 */
  restorePendingChanges: (changes: Record<string, PendingChanges>) => void;
  reset: () => void;
}

const emptyState = {
  pendingChangesCache: {},
  submittingTableKeys: {},
  rowSelectionCache: {},
  scrollPositionCache: {},
};

export const useTableUiStore = create<TableUiState>((set, get) => ({
  ...emptyState,

  setPendingChange: (connId, database, table, changeKey, change) => {
    const key = tableKey(connId, database, table);
    if (get().submittingTableKeys[key]) return;
    set((s) => ({
      pendingChangesCache: {
        ...s.pendingChangesCache,
        [key]: { ...s.pendingChangesCache[key], [changeKey]: change },
      },
    }));
  },

  removePendingChange: (connId, database, table, changeKey) => {
    const key = tableKey(connId, database, table);
    const { submittingTableKeys, pendingChangesCache } = get();
    const pending = pendingChangesCache[key];
    if (submittingTableKeys[key] || !pending || !(changeKey in pending)) return;
    const next = omitKey(pending, changeKey);
    set({
      pendingChangesCache:
        Object.keys(next).length === 0
          ? omitKey(pendingChangesCache, key)
          : { ...pendingChangesCache, [key]: next },
    });
  },

  clearPendingChanges: (connId, database, table) => {
    const key = tableKey(connId, database, table);
    const { submittingTableKeys, pendingChangesCache } = get();
    if (submittingTableKeys[key] || !(key in pendingChangesCache)) return;
    set({ pendingChangesCache: omitKey(pendingChangesCache, key) });
  },

  getPendingChangesForTable: (connId, database, table) =>
    new Map(
      Object.entries(
        get().pendingChangesCache[tableKey(connId, database, table)] ?? {}
      )
    ),

  setRowSelection: (connId, database, table, rowKeys) =>
    set((s) => ({
      rowSelectionCache: {
        ...s.rowSelectionCache,
        [tableKey(connId, database, table)]: rowKeys,
      },
    })),

  clearRowSelection: (connId, database, table) =>
    get().invalidateRows(tableKey(connId, database, table)),

  setScrollPosition: (connId, database, table, position) => {
    const key = tableKey(connId, database, table);
    const { scrollPositionCache } = get();
    const previous = scrollPositionCache[key];
    if (previous?.top === position.top && previous.left === position.left)
      return;
    set({ scrollPositionCache: { ...scrollPositionCache, [key]: position } });
  },

  lockPendingChanges: (key) => {
    const lock = Symbol(key);
    set((s) => ({
      submittingTableKeys: { ...s.submittingTableKeys, [key]: lock },
    }));
    return () => {
      const { submittingTableKeys } = get();
      if (submittingTableKeys[key] === lock)
        set({ submittingTableKeys: omitKey(submittingTableKeys, key) });
    };
  },

  closeTable: (key) =>
    set((s) => ({
      pendingChangesCache: s.submittingTableKeys[key]
        ? s.pendingChangesCache
        : omitKey(s.pendingChangesCache, key),
      rowSelectionCache: omitKey(s.rowSelectionCache, key),
      scrollPositionCache: omitKey(s.scrollPositionCache, key),
    })),

  invalidateRows: (key, options) => {
    const { rowSelectionCache, pendingChangesCache } = get();
    if (key in rowSelectionCache)
      set({ rowSelectionCache: omitKey(rowSelectionCache, key) });
    if (options?.discardChanges && key in pendingChangesCache)
      set({ pendingChangesCache: omitKey(pendingChangesCache, key) });
  },

  closeTablesByPrefix: (prefix) =>
    set((s) => ({
      pendingChangesCache: omitPrefix(s.pendingChangesCache, prefix),
      rowSelectionCache: omitPrefix(s.rowSelectionCache, prefix),
      scrollPositionCache: omitPrefix(s.scrollPositionCache, prefix),
    })),

  unlockByPrefix: (prefix) =>
    set((s) => ({
      submittingTableKeys: omitPrefix(s.submittingTableKeys, prefix),
    })),

  restorePendingChanges: (changes) =>
    set((s) => ({
      pendingChangesCache: { ...s.pendingChangesCache, ...changes },
    })),

  reset: () => set(emptyState),
}));

export const hasPendingChanges = (key: string) =>
  Object.keys(useTableUiStore.getState().pendingChangesCache[key] ?? {})
    .length > 0;
