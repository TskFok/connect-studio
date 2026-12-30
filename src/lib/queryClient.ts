import { QueryClient } from "@tanstack/react-query";

/** 全应用共用；各工作台的查询键以工作台名开头，例如 ["es", …]，以便只清理自己的缓存。 */
export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // 请求都经由 Tauri 命令发出，目标常是本机或内网；浏览器判断为离线时也要照常执行。
      networkMode: "always",
      retry: false,
      refetchOnWindowFocus: false,
    },
    mutations: { networkMode: "always" },
  },
});

/**
 * 写入后重新读取。先取消进行中的读取，否则尚未完成首次加载的查询会沿用旧请求，读不到刚写入的数据。
 * 读取失败不抛出，由使用数据的界面提示。
 */
export async function refreshQueries(queryKey: readonly unknown[]) {
  await queryClient.cancelQueries({ queryKey });
  await queryClient.invalidateQueries({ queryKey });
}
