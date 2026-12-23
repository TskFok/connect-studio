import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { WhereFilterBuilder } from "../WhereFilterBuilder";
import { type WhereFilterConfig } from "../../../utils/whereFilterUtils";
import type { ColumnInfo, DatabaseType } from "../../../types";

/** 筛选弹窗：编辑筛选条件，点击「保存并应用」后才真正应用筛选。 */
export function TableFilterModal({
  open,
  onClose,
  connId,
  database,
  table,
  columns,
  tableStructure,
  currentDatabaseType,
  filterRows,
  onFilter,
  onClear,
}: {
  open: boolean;
  onClose: () => void;
  connId: string;
  database: string;
  table: string;
  columns: string[];
  tableStructure: ColumnInfo[] | null;
  currentDatabaseType: DatabaseType;
  filterRows: WhereFilterConfig[] | undefined;
  onFilter: (clause: string, rows?: WhereFilterConfig[]) => void;
  onClear: () => void;
}) {
  return (
    <WorkspaceDialog
      title="筛选"
      open={open}
      onClose={onClose}
      panelClassName="max-w-[800px]"
    >
      {/* 正文滚动容器会裁切聚焦框，四周留出余量。 */}
      <div className="py-1 pl-1">
        <WhereFilterBuilder
          key={`${connId}-${database}-${table}`}
          columns={tableStructure?.map((c) => c.name) ?? columns}
          columnTypes={
            tableStructure
              ? Object.fromEntries(
                  tableStructure.map((c) => [c.name, c.column_type])
                )
              : undefined
          }
          databaseType={currentDatabaseType}
          initialFilterRows={filterRows}
          primaryButtonText="保存并应用"
          autoFocusPrimary
          clearButtonText="清空筛选"
          onFilter={(clause, rows) => {
            onFilter(clause, rows);
            onClose();
          }}
          onClear={() => {
            onClear();
            onClose();
          }}
        />
      </div>
    </WorkspaceDialog>
  );
}
