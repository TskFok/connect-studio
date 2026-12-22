import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { SqlBlock } from "../../common/SqlBlock";

/** 查看当前（或筛选后）数据查询对应的 SQL。 */
export function QuerySqlPreviewModal({
  open,
  filtered,
  sql,
  onClose,
  onCopy,
}: {
  open: boolean;
  filtered: boolean;
  sql: string;
  onClose: () => void;
  onCopy: () => void;
}) {
  return (
    <WorkspaceDialog
      title={filtered ? "筛选后的查询 SQL" : "当前查询 SQL"}
      open={open}
      onClose={onClose}
      panelClassName="max-w-[720px]"
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            关闭
          </Button>
          <Button onClick={onCopy}>复制 SQL</Button>
        </>
      }
    >
      <SqlBlock sql={sql} />
    </WorkspaceDialog>
  );
}
