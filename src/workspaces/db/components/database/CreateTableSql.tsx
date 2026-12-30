import { useShallow } from "zustand/react/shallow";
import { Copy, RefreshCw } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useSchemaQuery } from "../../hooks/useSchemaQuery";
import * as api from "../../services/tauriCommands";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";
import { SqlBlock } from "../common/SqlBlock";
import { toast } from "../../utils/toast";

export function CreateTableSql() {
  const { activeConnection } = useConnectionStore();
  const { selectedDatabase, selectedTable } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
    }))
  );

  const connId = activeConnection?.connId ?? "";
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";

  const { data, loading, failed, error, dismissError, reload } = useSchemaQuery({
    name: "table-definition",
    scope: [connId, database, table],
    load: () => api.getTableDefinition(connId, database, table),
    onError: (message) => console.error("获取创建表 SQL 失败:", message),
  });
  const sql = failed ? "" : (data ?? "");

  const handleCopy = async () => {
    if (!sql) return;
    try {
      await copyTextWithBreadcrumb(sql, "create-table-sql", {
        database,
        table,
      });
      toast.success("已复制到剪贴板");
    } catch {
      toast.error("复制失败");
    }
  };

  if (!database || !table) {
    return (
      <div className="p-6 text-center text-muted-foreground">
        请先选择数据表
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      <div className="mb-3 flex items-center justify-between">
        <div className="flex gap-2">
          <Button
            variant="outline"
            size="compact-sm"
            onClick={() => void reload()}
            disabled={loading}
          >
            <RefreshCw className={loading ? "animate-spin" : undefined} />
            刷新
          </Button>
          <Button
            variant="outline"
            size="compact-sm"
            onClick={() => void handleCopy()}
            disabled={!sql}
          >
            <Copy />
            复制
          </Button>
        </div>
        <span className="text-xs text-muted-foreground">
          {database}.{table}
        </span>
      </div>

      {error && (
        <Alert
          variant="destructive"
          title="获取创建表 SQL 失败"
          onClose={dismissError}
          className="mb-3"
        >
          {error}
        </Alert>
      )}

      <div className="min-h-0 flex-1 overflow-auto rounded border border-solid border-border bg-muted">
        <SqlBlock
          sql={sql || "-- 暂无建表语句"}
          className="p-4 text-[13px]"
        />
      </div>
    </div>
  );
}
