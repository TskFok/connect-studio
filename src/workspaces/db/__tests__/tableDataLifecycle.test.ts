// 失效、写入与在途请求交错时的行为：迟到的响应不写回，写入期间旧页不被回收。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import {
  RESULT_CACHE_BUDGET_BYTES,
  resultCacheController,
} from "../utils/resultCacheBudget";

vi.mock("../services/tauriCommands", () => ({
  queryTableData: vi.fn(),
  queryTableCount: vi.fn(),
  cancelTableQuery: vi.fn(),
  insertRow: vi.fn(),
  updateRow: vi.fn(),
  batchUpdateRows: vi.fn(),
  deleteRows: vi.fn(),
}));

import * as api from "../services/tauriCommands";

const mockApi = vi.mocked(api);
const users = ["c", "d", "users"] as const;
const usersKey = "c|d|users";
const store = () => useTableDataStore.getState();

const page = (name: string) => ({
  columns: ["id", "name"],
  rows: [[1, name]],
  total: 0,
  execution_time_ms: 1,
});

function defer<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** 等待迟到的回调执行完。 */
const flush = () => new Promise((resolve) => setTimeout(resolve));

async function openUsers(name = "旧") {
  mockApi.queryTableData.mockResolvedValueOnce(page(name));
  mockApi.queryTableCount.mockResolvedValueOnce(10);
  store().switchToTable(...users);
  await store().loadData(...users);
  await vi.waitFor(() => {
    expect(store().dataLoading).toBe(false);
    expect(store().total).toBe(10);
  });
}

beforeEach(() => {
  vi.resetAllMocks();
  store().reset();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

describe("失效时的在途请求", () => {
  it("标记过期后，之前发出的数据和总数都不写回", async () => {
    await openUsers();
    const data = defer<ReturnType<typeof page>>();
    const count = defer<number>();
    mockApi.queryTableData.mockReturnValueOnce(data.promise);
    mockApi.queryTableCount.mockReturnValueOnce(count.promise);
    store().setWhereClause("id > 0");
    await store().loadData(...users);

    store().markTableDataStale(...users);
    expect(store()).toMatchObject({
      dataLoading: false,
      totalCountLoading: false,
      canCancelLoad: false,
      totalCountStale: true,
    });
    data.resolve(page("迟到"));
    count.resolve(99);
    await flush();
    expect(store().rows).toEqual([[1, "旧"]]);
    expect(store().countCache).toEqual({});
    expect(store().staleTableKeys).toEqual({ [usersKey]: true });

    mockApi.queryTableData.mockResolvedValueOnce(page("新"));
    mockApi.queryTableCount.mockResolvedValueOnce(5);
    await store().loadData(...users);
    await vi.waitFor(() => expect(store().rows).toEqual([[1, "新"]]));
    expect(store().staleTableKeys).toEqual({});
  });

  it("清空表后重新读取，清空前发出的总数不写回", async () => {
    const before = defer<number>();
    mockApi.queryTableData.mockResolvedValueOnce(page("旧"));
    mockApi.queryTableCount.mockReturnValueOnce(before.promise);
    store().switchToTable(...users);
    await store().loadData(...users);
    await vi.waitFor(() => expect(store().dataLoading).toBe(false));

    mockApi.queryTableData.mockResolvedValueOnce({ ...page(""), rows: [] });
    mockApi.queryTableCount.mockResolvedValueOnce(0);
    store().afterTableDataCleared(...users);
    await vi.waitFor(() => {
      expect(store().rows).toEqual([]);
      expect(store().totalCountLoading).toBe(false);
    });
    before.resolve(10);
    await flush();
    expect(store().total).toBe(0);
    expect(store().countCache).toEqual({ [`${usersKey}|`]: 0 });
  });

  it.each([
    ["关闭标签", () => store().removeTableFromCache(...users)],
    ["删除表", () => store().dropTableCache(...users)],
    ["删除数据库", () => store().dropDatabaseCache("c", "d")],
    ["断开连接", () => store().removeConnectionCache("c")],
  ])("%s后，迟到的数据和总数不重建缓存", async (_label, invalidate) => {
    const data = defer<ReturnType<typeof page>>();
    const count = defer<number>();
    mockApi.queryTableData.mockReturnValueOnce(data.promise);
    mockApi.queryTableCount.mockReturnValueOnce(count.promise);
    store().switchToTable(...users);
    await store().loadData(...users);

    invalidate();
    data.resolve(page("迟到"));
    count.resolve(99);
    await flush();
    expect(store()).toMatchObject({
      activeTableKey: null,
      rows: [],
      dataLoading: false,
      totalCountLoading: false,
      canCancelLoad: false,
      tableDataCache: {},
      countCache: {},
    });
  });
});

it("写入期间固定旧页，写入失败后才允许回收", async () => {
  await openUsers();
  const write = defer<number>();
  mockApi.insertRow.mockReturnValueOnce(write.promise);
  const inserting = store().insertRow(...users, { name: "x" });
  const release = resultCacheController.pin("pressure");
  resultCacheController.track({
    key: "pressure",
    estimatedBytes: RESULT_CACHE_BUDGET_BYTES,
    evict: () => {},
  });
  try {
    expect(store().retention).toBe("resident");
    write.reject("插入失败");
    await expect(inserting).rejects.toBe("插入失败");
    expect(store().retention).toBe("evicted");
  } finally {
    resultCacheController.remove("pressure");
    release();
  }
});

it("批量提交已写入但刷新失败时只记录错误，不视为整批回滚", async () => {
  await openUsers();
  mockApi.batchUpdateRows.mockResolvedValueOnce(1);
  mockApi.queryTableData.mockRejectedValueOnce("刷新失败");
  await expect(
    store().batchUpdateCells(...users, [
      { primaryKeys: { id: 1 }, updates: { name: "新" } },
    ])
  ).resolves.toBe(1);
  expect(store()).toMatchObject({
    dataLoading: false,
    dataError: "刷新失败",
  });
  expect(useTableUiStore.getState().submittingTableKeys).toEqual({});
});
