import { useMemo } from "react";
import { Copy } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useShallow } from "zustand/react/shallow";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { normalizeDatabaseType } from "../../utils/connectionConfig";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";
import {
  buildTableSqlExamples,
  type TableSqlExample,
} from "../../utils/tableSqlExamples";
import { SqlBlock } from "../common/SqlBlock";
import { toast } from "../../utils/toast";

export function TableSqlExamples() {
  const { selectedDatabase, selectedTable, selectedTableInfo, tableStructure } =
    useDatabaseStore(
      useShallow((s) => ({
        selectedDatabase: s.selectedDatabase,
        selectedTable: s.selectedTable,
        selectedTableInfo: s.selectedTableInfo,
        tableStructure: s.tableStructure,
      }))
    );
  const databaseType = useConnectionStore(
    (s) => s.activeConnection?.config.database_type
  );
  const isView = selectedTableInfo?.table_type === "VIEW";
  const examples = useMemo(
    () =>
      selectedDatabase && selectedTable && tableStructure
        ? buildTableSqlExamples({
            database: selectedDatabase,
            table: selectedTable,
            columns: tableStructure,
            dialect: normalizeDatabaseType(databaseType),
            isView,
          })
        : [],
    [selectedDatabase, selectedTable, tableStructure, databaseType, isView]
  );

  const handleCopy = async (example: TableSqlExample) => {
    try {
      await copyTextWithBreadcrumb(example.sql, "table-sql-example", {
        database: selectedDatabase,
        table: selectedTable,
        example: example.id,
      });
      toast.success("SQL 已复制");
    } catch {
      toast.error("复制失败");
    }
  };

  return (
    <div className="h-full overflow-auto pr-2">
      <div className="mb-4">
        <h5 className="m-0 mb-1 text-base font-semibold text-foreground">
          SQL 示例
        </h5>
        <p className="m-0 text-muted-foreground">
          {
            "基于当前表结构生成。复制后请将 <…> 占位符替换为实际值，字符串需加单引号。"
          }
        </p>
      </div>
      {examples.map((example) => (
        <article
          key={example.id}
          aria-label={example.title}
          className="mb-4 overflow-hidden rounded-md border border-solid border-border"
        >
          <div className="flex items-center justify-between gap-3 px-4 py-3">
            <div className="min-w-0">
              <div className="font-semibold text-foreground">
                {example.title}
              </div>
              <div className="mt-1 text-xs text-muted-foreground">
                {example.description}
              </div>
            </div>
            <Button
              variant="outline"
              size="compact-sm"
              aria-label={`复制${example.title} SQL`}
              onClick={() => void handleCopy(example)}
            >
              <Copy />
              复制 SQL
            </Button>
          </div>
          <SqlBlock
            sql={example.sql}
            className="rounded-none border-0 border-t border-solid border-border px-4 text-[13px]"
          />
        </article>
      ))}
    </div>
  );
}
