import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { SqlBlock } from "./SqlBlock";

/** 只读查看对象的定义语句。sql 为 null 表示仍在加载。 */
export function DefinitionDialog({
  title,
  sql,
  onClose,
}: {
  title: string;
  sql: string | null;
  onClose: () => void;
}) {
  return (
    <WorkspaceDialog
      open
      title={title}
      panelClassName="max-w-3xl"
      onClose={onClose}
    >
      {sql === null ? (
        <div role="status" className="p-6 text-center text-muted-foreground">
          加载中...
        </div>
      ) : (
        <SqlBlock sql={sql} />
      )}
    </WorkspaceDialog>
  );
}
