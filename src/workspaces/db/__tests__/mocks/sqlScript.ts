import { vi } from "vitest";
import * as api from "../../services/tauriCommands";

/**
 * 模拟后端执行脚本：逐条调用 `api.executeSql` 的模拟实现并回传结果，出错或被停止时结束。
 * @param notice 脚本结束时附带的提示
 */
export function mockSqlScript(notice: string | null = null) {
  const stopped = new Set<string>();
  vi.mocked(api.stopSqlScript).mockImplementation(async (_connId, id) => {
    stopped.add(id);
    return true;
  });
  vi.mocked(api.executeSqlScript).mockImplementation(
    async (connId, database, statements, id, onResult) => {
      let completed = 0;
      for (const sql of statements) {
        if (stopped.has(id))
          return { completed, error: "已停止执行后续语句", notice };
        let result;
        try {
          result = await api.executeSql(connId, database, sql, id);
        } catch (e) {
          return { completed, error: String(e), notice };
        }
        onResult(result);
        completed += 1;
      }
      return { completed, error: null, notice };
    }
  );
}
