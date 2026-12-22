import { Alert } from "@/components/ui/alert";
import type { DataTaskResult as TaskResult } from "../../types/dataTasks";
import {
  describeDataTaskProgress,
  formatDataCount,
} from "../../utils/dataTaskProgress";
import { TaskSection } from "./TaskSection";
export function DataTaskResult({ result }: { result: TaskResult }) {
  return (
    <div className="flex flex-col gap-3">
      <Alert
        variant={
          result.commit_state === "committed"
            ? "success"
            : result.commit_state === "unknown" ||
                result.commit_state === "partial"
              ? "warning"
              : "info"
        }
        title={describeDataTaskProgress(result.status)}
      >
        {result.error?.message && <div>{result.error.message}</div>}
        {result.commit_state === "rolled_back" && (
          <div>目标业务表数据已回滚；序列或自增计数可能存在间隙。</div>
        )}
        {result.commit_state === "unknown" && (
          <div>请核对目标数据和数据库提交状态，不要直接重复执行。</div>
        )}
      </Alert>
      {result.tables.map((table) => (
        <TaskSection key={table.table_id} title={table.target_table}>
          <div>
            已写入 {formatDataCount(table.counts.written)} 行，已验证{" "}
            {formatDataCount(table.counts.verified)} 行
          </div>
        </TaskSection>
      ))}
      {result.cleanup_errors.map((error, i) => (
        <Alert
          key={i}
          variant="warning"
          title={`数据文件或连接清理失败：${error}`}
        />
      ))}
    </div>
  );
}
