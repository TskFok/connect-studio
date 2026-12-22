import {
  ConsoleExportDialog,
} from "../../components/console/console-export-dialog";
import {
  ConsoleImportDialog,
} from "../../components/console/console-import-dialog";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { Input } from "@/components/ui/input";
import type { ConnectionProfile } from "../../types/connections";
import type { AppStateView } from "../../providers/app-state";
import type { RequestLibrary } from "./use-request-library";

/** 已保存请求的编辑、删除确认、导出与导入对话框。 */
export function RequestLibraryDialogs({
  library,
  connections,
  selectedConnection,
  requestCount,
}: {
  library: RequestLibrary;
  connections: AppStateView["connections"];
  selectedConnection: ConnectionProfile;
  requestCount: number;
}) {
  return (
    <>
    <WorkspaceDialog
      open={library.requestDialogOpen}
      title="编辑请求"
      description="修改请求名称与标签，不影响请求内容。"
      onClose={() => library.setRequestDialogOpen(false)}
      onConfirm={library.submitRequestDialog}
      confirmDisabled={!library.requestName.trim()}
      footer={
        <>
          <Button variant="outline" size="compact" onClick={() => library.setRequestDialogOpen(false)}>
            取消
          </Button>
          <Button size="compact" onClick={library.submitRequestDialog} disabled={!library.requestName.trim()}>
            保存
          </Button>
        </>
      }
    >
      <div className="grid gap-5">
        <label className="block">
          <span className="mb-2 block text-sm font-semibold text-foreground">请求名称</span>
          <Input size="compact" value={library.requestName} onChange={(event) => library.setRequestName(event.target.value)} />
        </label>
        <label className="block">
          <span className="mb-2 block text-sm font-semibold text-foreground">标签</span>
          <Input
            size="compact"
            placeholder="例如 巡检，排障（多个标签用逗号分隔）"
            value={library.requestTagsInput}
            onChange={(event) => library.setRequestTagsInput(event.target.value)}
          />
        </label>
      </div>
    </WorkspaceDialog>

    <WorkspaceDialog
      open={library.pendingDelete != null}
      title="确认删除"
      description={library.pendingDelete ? `确定删除请求“${library.pendingDelete.name}”吗？` : ""}
      onClose={() => library.setPendingDelete(null)}
      onConfirm={library.submitDeleteDialog}
      footer={
        <>
          <Button variant="outline" size="compact" onClick={() => library.setPendingDelete(null)}>
            取消
          </Button>
          <Button variant="destructive" size="compact" onClick={library.submitDeleteDialog}>
            删除
          </Button>
        </>
      }
    >
      <div className="text-sm leading-7 text-muted-foreground">删除后不可恢复。</div>
    </WorkspaceDialog>

    <ConsoleExportDialog
      open={library.exportDialogOpen}
      connectionName={selectedConnection.name}
      requestCount={requestCount}
      exporting={library.exporting}
      onClose={() => library.setExportDialogOpen(false)}
      onConfirm={library.handleConfirmExport}
    />

    <ConsoleImportDialog
      open={library.importDialogOpen}
      fileName={library.pendingImport?.fileName ?? ""}
      encrypted={library.pendingImport?.encrypted ?? false}
      payload={library.pendingImport?.payload ?? null}
      connections={connections.map((connection) => ({ id: connection.id, name: connection.name }))}
      defaultConnectionId={selectedConnection.id}
      errorMessage={library.importError}
      importing={library.importing}
      onClose={library.cancelImport}
      onConfirm={library.handleConfirmImport}
    />
    </>
  );
}
