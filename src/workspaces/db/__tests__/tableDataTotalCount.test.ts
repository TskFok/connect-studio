import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useTableDataStore } from "../stores/tableDataStore";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands", () => ({
  queryTableData: vi.fn(),
  queryTableCount: vi.fn(),
  cancelTableQuery: vi.fn(),
  insertRow: vi.fn(),
  deleteRows: vi.fn(),
}));

const mockApi = vi.mocked(api);
const state = () => useTableDataStore.getState();
const t1 = ["conn", "db", "t1"] as const;
const t2 = ["conn", "db", "t2"] as const;
const t1Key = "conn|db|t1";

function deferCount() {
  let resolve!: (total: number) => void;
  let reject!: (reason: unknown) => void;
  mockApi.queryTableCount.mockReturnValueOnce(
    new Promise<number>((res, rej) => {
      resolve = res;
      reject = rej;
    })
  );
  return { resolve, reject };
}

/** 等待已完成请求的回调执行完。 */
const flush = () => new Promise((resolve) => setTimeout(resolve));

async function load(table: readonly [string, string, string]) {
  await state().loadData(...table);
  await vi.waitFor(() => expect(state().dataLoading).toBe(false));
}

/** t1 的行已显示、总数仍在统计时切到 t2。 */
async function leaveT1WhileCounting() {
  const count = deferCount();
  state().switchToTable(...t1);
  await load(t1);
  state().switchToTable(...t2);
  mockApi.queryTableCount.mockResolvedValueOnce(7);
  await load(t2);
  await vi.waitFor(() => expect(state().total).toBe(7));
  return count;
}

beforeEach(() => {
  state().reset();
  vi.resetAllMocks();
  vi.spyOn(console, "error").mockImplementation(() => {});
  mockApi.queryTableData.mockImplementation(async (_c, _d, table) => ({
    columns: ["id"],
    rows: [[table]],
    total: 0,
    execution_time_ms: 1,
  }));
  mockApi.cancelTableQuery.mockResolvedValue(true);
  mockApi.insertRow.mockResolvedValue(1);
  mockApi.deleteRows.mockResolvedValue(1);
});

afterEach(() => vi.restoreAllMocks());

describe("统计期间切换表", () => {
  it("迟到的总数写回原表，不影响当前显示的表", async () => {
    const count = await leaveT1WhileCounting();
    count.resolve(5000);
    await flush();
    expect(state()).toMatchObject({ activeTableKey: "conn|db|t2", total: 7 });

    expect(state().switchToTable(...t1)).toBe(true);
    expect(state()).toMatchObject({
      total: 5000,
      totalCountUnknown: false,
      totalCountStale: false,
      totalCountLoading: false,
    });
  });

  it("统计未完成时切回，继续显示统计中并可中断，完成后更新", async () => {
    const count = await leaveT1WhileCounting();
    expect(state().switchToTable(...t1)).toBe(true);
    expect(state()).toMatchObject({
      totalCountUnknown: true,
      totalCountLoading: true,
      canCancelLoad: true,
    });
    count.resolve(5000);
    await flush();
    expect(state()).toMatchObject({
      total: 5000,
      totalCountUnknown: false,
      totalCountLoading: false,
      canCancelLoad: false,
    });
  });

  it("切走后统计失败，切回时标记总数未知，不当作 0 写入缓存", async () => {
    const count = await leaveT1WhileCounting();
    count.reject("timeout");
    await flush();
    expect(state()).toMatchObject({ total: 7, totalCountUnknown: false });
    state().switchToTable(...t1);
    expect(state()).toMatchObject({
      totalCountUnknown: true,
      totalCountLoading: false,
      rows: [["t1"]],
    });
    expect(state().countCache[`${t1Key}|`]).toBeUndefined();
  });

  it("切回并中断后，迟到的总数不写回", async () => {
    const count = await leaveT1WhileCounting();
    state().switchToTable(...t1);
    await state().cancelLoad();
    count.resolve(5000);
    await flush();
    expect(state()).toMatchObject({
      totalCountUnknown: true,
      totalCountLoading: false,
    });
    expect(state().countCache[`${t1Key}|`]).toBeUndefined();
  });

  it.each([
    ["写入", () => state().deleteRows(...t1, [{ id: 1 }])],
    ["清空表", () => state().afterTableDataCleared(...t1)],
    ["数据任务", () => state().markTableDataStale(...t1)],
    ["关闭标签", () => state().removeTableFromCache(...t1)],
  ])("%s使旧统计失效，迟到的总数不写回", async (_label, invalidate) => {
    const count = await leaveT1WhileCounting();
    await invalidate();
    count.resolve(5000);
    await flush();
    expect(state().countCache[`${t1Key}|`]).toBeUndefined();
    expect(state().tableDataCache[t1Key]?.total ?? 0).toBe(0);
    expect(state().total).toBe(7);
  });

  it("可能过期的总数切表恢复后，不作为有效统计复用", async () => {
    mockApi.queryTableCount.mockResolvedValueOnce(100);
    await load(t1);
    await vi.waitFor(() => expect(state().total).toBe(100));
    await state().insertRow(...t1, { id: 2 });
    state().switchToTable(...t2);
    state().switchToTable(...t1);
    expect(state()).toMatchObject({ total: 100, totalCountStale: true });
    expect(state().countCache[`${t1Key}|`]).toBeUndefined();
  });
});

describe("统计失败", () => {
  it("首次统计失败时保留行并标记总数未知，刷新分页后恢复", async () => {
    mockApi.queryTableCount.mockRejectedValueOnce("timeout");
    await load(t1);
    await flush();
    expect(state()).toMatchObject({
      rows: [["t1"]],
      dataError: null,
      totalCountUnknown: true,
      totalCountLoading: false,
    });
    mockApi.queryTableCount.mockResolvedValueOnce(5000);
    await expect(state().refreshPagination(...t1)).resolves.toBe(true);
    expect(state()).toMatchObject({ total: 5000, totalCountUnknown: false });
    expect(state().tableDataCache[t1Key]).toMatchObject({
      total: 5000,
      totalCountUnknown: false,
    });
  });

  it("新筛选统计失败时，不沿用上一次筛选的总数", async () => {
    mockApi.queryTableCount.mockResolvedValueOnce(5000);
    await load(t1);
    await vi.waitFor(() => expect(state().total).toBe(5000));
    state().setWhereClause("id = 1");
    mockApi.queryTableCount.mockRejectedValueOnce("timeout");
    await load(t1);
    await flush();
    expect(state()).toMatchObject({ total: 0, totalCountUnknown: true });

    state().setWhereClause("");
    await load(t1);
    expect(state()).toMatchObject({ total: 5000, totalCountUnknown: false });
  });

  it("新筛选加载失败后中断统计，不改写旧筛选快照的总数", async () => {
    mockApi.queryTableCount.mockResolvedValueOnce(100);
    await load(t1);
    await vi.waitFor(() => expect(state().total).toBe(100));
    state().setWhereClause("id = 1");
    mockApi.queryTableData.mockRejectedValueOnce("语法错误");
    deferCount();
    await load(t1);
    await state().cancelLoad();
    expect(state().totalCountUnknown).toBe(true);
    expect(state().tableDataCache[t1Key]).toMatchObject({
      whereClause: "",
      total: 100,
      totalCountUnknown: false,
    });
  });

  it("刷新分页失败时保留已知总数并标记可能不准，切表后仍保留", async () => {
    mockApi.queryTableCount.mockResolvedValueOnce(100);
    await load(t1);
    await vi.waitFor(() => expect(state().total).toBe(100));
    mockApi.queryTableCount.mockRejectedValueOnce("timeout");
    await expect(state().refreshPagination(...t1)).rejects.toBe("timeout");
    const expected = {
      total: 100,
      totalCountStale: true,
      totalCountUnknown: false,
      totalCountLoading: false,
    };
    expect(state()).toMatchObject(expected);
    state().switchToTable(...t2);
    state().switchToTable(...t1);
    expect(state()).toMatchObject(expected);
  });

  it("从未统计成功时刷新分页失败，仍为总数未知", async () => {
    mockApi.queryTableCount.mockRejectedValue("timeout");
    await load(t1);
    await flush();
    await expect(state().refreshPagination(...t1)).rejects.toBe("timeout");
    expect(state()).toMatchObject({
      totalCountUnknown: true,
      totalCountLoading: false,
    });
  });
});

describe("同一条件的多次统计", () => {
  it("统计期间翻页沿用进行中的统计，不重复请求", async () => {
    const count = deferCount();
    await load(t1);
    state().setPage(2, "next");
    await load(t1);
    expect(mockApi.queryTableCount).toHaveBeenCalledTimes(1);
    expect(state().totalCountLoading).toBe(true);
    count.resolve(5000);
    await flush();
    expect(state()).toMatchObject({
      page: 2,
      total: 5000,
      totalCountUnknown: false,
      totalCountLoading: false,
    });
  });

  it("较早的统计晚于较新的统计返回时被忽略", async () => {
    const older = deferCount();
    await load(t1);
    mockApi.queryTableCount.mockResolvedValueOnce(99);
    await state().refreshPagination(...t1);
    older.resolve(100);
    await flush();
    expect(state()).toMatchObject({ total: 99, totalCountLoading: false });
    expect(state().countCache[`${t1Key}|`]).toBe(99);
  });

  it("较早的统计失败时，不结束仍在进行的统计", async () => {
    const older = deferCount();
    await load(t1);
    const newer = deferCount();
    const refresh = state().refreshPagination(...t1);
    older.reject("timeout");
    await flush();
    expect(state().totalCountLoading).toBe(true);
    newer.resolve(99);
    await refresh;
    expect(state()).toMatchObject({
      total: 99,
      totalCountStale: false,
      totalCountLoading: false,
    });
  });
});
