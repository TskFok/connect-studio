import { onlineManager, QueryObserver } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { queryClient, refreshQueries } from "./queryClient";

afterEach(() => { onlineManager.setOnline(true); });

describe("共用的查询客户端", () => {
  it("浏览器判断为离线时仍执行读取与写入", async () => {
    onlineManager.setOnline(false);
    await expect(queryClient.fetchQuery({ queryKey: ["test"], queryFn: async () => "数据" })).resolves.toBe("数据");
    const mutation = queryClient.getMutationCache().build(queryClient, { mutationFn: async () => "已保存" });
    await expect(mutation.execute(undefined)).resolves.toBe("已保存");
  });

  it("首次加载期间刷新会重新读取，不采用较早的结果", async () => {
    const calls: ((value: string) => void)[] = [];
    const queryFn = vi.fn(() => new Promise<string>((resolve) => { calls.push(resolve); }));
    const observer = new QueryObserver(queryClient, { queryKey: ["test", "list"], queryFn });
    const stop = observer.subscribe(() => undefined);
    const refreshed = refreshQueries(["test"]);
    await vi.waitFor(() => expect(queryFn).toHaveBeenCalledTimes(2));
    calls[1]!("写入后");
    await refreshed;
    calls[0]!("写入前");
    await Promise.resolve();
    expect(observer.getCurrentResult().data).toBe("写入后");
    stop();
  });

  it("每个用例开始时没有先前用例的缓存", () => {
    expect(queryClient.getQueryCache().getAll()).toEqual([]);
  });
});
