import { useRef } from "react";
import { Modal } from "antd";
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
  const filterApplyButtonRef = useRef<HTMLButtonElement>(null);
  return (
    <Modal
      title="筛选"
      open={open}
      afterOpenChange={(visible) => {
        if (visible) filterApplyButtonRef.current?.focus();
      }}
      onCancel={onClose}
      footer={null}
      width={760}
      destroyOnHidden
    >
      <WhereFilterBuilder
        key={`${connId}-${database}-${table}-${open ? "open" : "closed"}`}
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
        primaryButtonRef={filterApplyButtonRef}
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
    </Modal>
  );
}
