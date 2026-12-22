import { Copy, Loader2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { copyTextWithBreadcrumb } from "../../utils/crashBreadcrumbs";
import { toast } from "../../utils/toast";
import { SqlBlock } from "./SqlBlock";

interface SqlPreviewModalProps {
  open: boolean;
  loading: boolean;
  sql: string[];
  error: string | null;
  onClose: () => void;
}

export function SqlPreviewModal({
  open,
  loading,
  sql,
  error,
  onClose,
}: SqlPreviewModalProps) {
  const sqlText = sql
    .map((statement) => `${statement.trim().replace(/;+$/, "")};`)
    .join("\n\n");
  const handleCopy = async () => {
    try {
      await copyTextWithBreadcrumb(sqlText, "schema-sql-preview");
      toast.success("SQL 已复制");
    } catch {
      toast.error("复制失败");
    }
  };

  return (
    <WorkspaceDialog
      title="SQL 预览"
      open={open}
      onClose={onClose}
      panelClassName="max-w-[760px]"
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            关闭
          </Button>
          <Button
            variant="outline"
            disabled={loading || !!error || !sqlText}
            onClick={() => void handleCopy()}
          >
            <Copy />
            复制 SQL
          </Button>
        </>
      }
    >
      {loading ? (
        <div
          role="status"
          aria-label="正在生成 SQL"
          className="flex justify-center p-8"
        >
          <Loader2 className="h-5 w-5 animate-spin text-primary" />
        </div>
      ) : error ? (
        <Alert variant="destructive" title="SQL 预览失败">
          {error}
        </Alert>
      ) : sqlText ? (
        <div className="space-y-3">
          <Alert title="以下 SQL 尚未执行，请返回表单保存后生效。" />
          <SqlBlock sql={sqlText} />
        </div>
      ) : (
        <Alert title="没有需要执行的 SQL" />
      )}
    </WorkspaceDialog>
  );
}
