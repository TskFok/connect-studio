import { Loader2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { SearchInput } from "../../common/SearchInput";
import { searchColumns } from "../tableDataUtils";
import type { useInsertStatementOutput } from "./useInsertStatementOutput";

type InsertStatementOutput = ReturnType<typeof useInsertStatementOutput>;

/** 「复制为 INSERT 语句 / 导出选中行为 SQL」的列选择弹窗。 */
export function InsertStatementModal({
  output,
  primaryKeyColumns,
}: {
  output: InsertStatementOutput;
  primaryKeyColumns: string[];
}) {
  const {
    insertOutput,
    insertColumnNames,
    insertSelectedColumns,
    setInsertSelectedColumns,
    insertColumnSearch,
    setInsertColumnSearch,
    insertOutputLoading,
    savingSql,
    dismissInsertModal,
    confirmInsertOutput,
  } = output;
  return (
    <WorkspaceDialog
      title={
        insertOutput === "file" ? "导出选中行为 SQL" : "复制为 INSERT 语句"
      }
      open={insertOutput !== null}
      panelClassName="max-w-[420px]"
      dismissible={!savingSql}
      onClose={dismissInsertModal}
      footer={
        <>
          <Button
            variant="outline"
            onClick={dismissInsertModal}
            disabled={savingSql}
          >
            取消
          </Button>
          <Button
            aria-busy={insertOutputLoading}
            disabled={insertSelectedColumns.length === 0 || insertOutputLoading}
            onClick={() => void confirmInsertOutput()}
          >
            {insertOutputLoading ? <Loader2 className="animate-spin" /> : null}
            {insertOutput === "file" ? "选择保存路径" : "复制"}
          </Button>
        </>
      }
    >
      <div className="mb-2 flex items-center justify-end">
        {insertColumnNames.length > 10 && (
          <SearchInput
            aria-label="搜索列名"
            placeholder="搜索列名..."
            value={insertColumnSearch}
            onChange={setInsertColumnSearch}
          />
        )}
        <Button
          variant="link"
          size="compact-sm"
          onClick={() => setInsertSelectedColumns(insertColumnNames)}
        >
          全选
        </Button>
        <Button
          variant="link"
          size="compact-sm"
          onClick={() => setInsertSelectedColumns([])}
        >
          全不选
        </Button>
      </div>
      {insertColumnNames.length === 0 ? (
        <div className="text-xs text-muted-foreground">没有可选择的列</div>
      ) : null}
      <div className="flex max-h-[360px] flex-col gap-1 overflow-y-auto">
        {searchColumns(insertColumnNames, insertColumnSearch).map((col) => (
          <Checkbox
            key={col}
            className="py-0.5 text-xs [overflow-wrap:anywhere]"
            checked={insertSelectedColumns.includes(col)}
            onChange={() =>
              setInsertSelectedColumns((prev) =>
                prev.includes(col)
                  ? prev.filter((name) => name !== col)
                  : [...prev, col]
              )
            }
          >
            {col}
            {primaryKeyColumns.includes(col) && (
              <Badge variant="warning" className="ml-1.5 px-1.5 py-0">
                主键
              </Badge>
            )}
          </Checkbox>
        ))}
      </div>
    </WorkspaceDialog>
  );
}
