import { useShallow } from "zustand/react/shallow";
import { useEffect, useState, useCallback } from "react";
import { Copy, RefreshCw } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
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

  const [sql, setSql] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const connId = activeConnection?.connId ?? "";
  const database = selectedDatabase ?? "";
  const table = selectedTable ?? "";

  const loadCreateTableSql = useCallback(async () => {
    if (!connId || !database || !table) return;
    try {
      setLoading(true);
      setError(null);
      const definition = await api.getTableDefinition(connId, database, table);
      setSql(definition);
    } catch (e) {
      const msg = String(e);
      console.error("获取创建表 SQL 失败:", msg);
      setError(msg);
      setSql("");
    } finally {
      setLoading(false);
    }
  }, [connId, database, table]);

  useEffect(() => {
    void loadCreateTableSql();
  }, [loadCreateTableSql]);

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
            onClick={() => void loadCreateTableSql()}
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
          onClose={() => setError(null)}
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
