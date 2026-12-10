import { useRef } from "react";
import {
  ArrowLeft,
  CirclePlus,
  Database,
  Download,
  PanelLeftClose,
  Pencil,
  Trash2,
  Upload,
  Zap,
} from "lucide-react";
import type { ConnectionProfile, SshProfile } from "../../types/connections";
import { Button } from "../ui/button";

export type ConnectionsSidebarPanelProps = {
  connections: ConnectionProfile[];
  currentConnectionId: string | null;
  testingConnectionId: string | null;
  getSshProfileForConnection: (connection: ConnectionProfile) => SshProfile | null;
  onCreateConnection: () => void;
  onExportClick: () => void;
  onImportFileSelected: (file: File) => void;
  onOpenConnection: (connectionId: string) => void;
  onTestConnection: (connection: ConnectionProfile) => void;
  onEditConnection: (connection: ConnectionProfile) => void;
  onDeleteConnection: (connection: ConnectionProfile) => void;
  onBackToDataHome?: () => void;
  onClose?: () => void;
  closeTitle?: string;
  className?: string;
};

export function ConnectionsSidebarPanel({
  connections,
  currentConnectionId,
  testingConnectionId,
  getSshProfileForConnection,
  onCreateConnection,
  onExportClick,
  onImportFileSelected,
  onOpenConnection,
  onTestConnection,
  onEditConnection,
  onDeleteConnection,
  onBackToDataHome,
  onClose,
  closeTitle = "隐藏侧边栏",
  className = "flex h-full min-h-0 flex-col overflow-hidden",
}: ConnectionsSidebarPanelProps) {
  const importInputRef = useRef<HTMLInputElement | null>(null);

  return (
    <div className={className}>
      <div className="mb-5 flex flex-col gap-3 border-b border-border pb-4">
        {onBackToDataHome ? (
          <Button
            variant="outline"
            size="sm"
            className="w-full justify-start gap-2 text-sidebar-foreground hover:text-foreground"
            onClick={onBackToDataHome}
          >
            <ArrowLeft className="h-3.5 w-3.5 shrink-0" />
            返回数据工作台
          </Button>
        ) : null}
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2.5">
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--accent-border)] bg-accent text-accent-foreground">
              <Database className="h-[18px] w-[18px]" aria-hidden="true" />
            </span>
            <div className="min-w-0">
              <h1 className="text-sm font-semibold leading-tight text-foreground">Elasticsearch</h1>
              <p className="mt-0.5 text-[10px] text-muted-foreground">连接管理</p>
            </div>
          </div>
          {onClose ? (
            <Button
              variant="ghost"
              size="icon"
              className="text-sidebar-foreground"
              title={closeTitle}
              aria-label={closeTitle}
              onClick={onClose}
            >
              <PanelLeftClose className="h-4 w-4" />
            </Button>
          ) : null}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto pr-0.5">
        <Button
          className="mb-3 w-full justify-start"
          onClick={onCreateConnection}
        >
          <CirclePlus className="mr-2 h-4 w-4" />
          新建连接
        </Button>
        <div className="flex gap-2 border-b border-border pb-4">
          <Button
            variant="outline"
            size="sm"
            className="flex-1 px-2 text-sidebar-foreground hover:text-foreground"
            onClick={() => importInputRef.current?.click()}
          >
            <Upload className="mr-1 h-3.5 w-3.5" />
            导入
          </Button>
          <input
            ref={importInputRef}
            type="file"
            accept="application/json,.json"
            className="hidden"
            onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (file) {
                onImportFileSelected(file);
              }
            }}
          />
          <Button
            variant="outline"
            size="sm"
            className="flex-1 px-2 text-sidebar-foreground hover:text-foreground"
            disabled={connections.length === 0}
            onClick={onExportClick}
          >
            <Download className="mr-1 h-3.5 w-3.5" />
            导出
          </Button>
        </div>

        <p className="mt-5 px-1 text-[10px] font-semibold uppercase tracking-[0.12em] text-muted-foreground">已保存连接</p>

        <div className="mt-2">
          {connections.length === 0 ? (
            <div className="rounded-md border border-dashed border-border bg-surface p-3 text-xs leading-5 text-muted-foreground">
              <p className="font-medium text-foreground">还没有任何连接</p>
              <p>点击「新建连接」后，连接会直接出现在这里。</p>
            </div>
          ) : (
            <div className="space-y-1.5">
              {connections.map((connection) => {
                const isCurrent = currentConnectionId === connection.id;
                const isTesting = testingConnectionId === connection.id;
                const sshProfile = getSshProfileForConnection(connection);

                return (
                  <div
                    key={connection.id}
                    role="button"
                    tabIndex={0}
                    aria-label={`${connection.name}，打开 Console`}
                    className={`cursor-pointer rounded-md border p-3 text-xs transition-colors ${
                      isCurrent
                        ? "border-[var(--accent-border)] bg-sidebar-accent text-sidebar-primary"
                        : "border-border bg-surface text-sidebar-foreground hover:bg-surface-muted hover:text-foreground"
                    }`}
                    onClick={() => onOpenConnection(connection.id)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        onOpenConnection(connection.id);
                      }
                    }}
                  >
                    <p className="truncate text-[13px] font-medium leading-snug">{connection.name}</p>
                    <p className={`mt-1 truncate font-mono text-[10px] ${isCurrent ? "text-sidebar-primary" : "text-muted-foreground"}`}>
                      {connection.baseUrl}
                    </p>
                    {connection.insecureTls || sshProfile ? (
                      <div className="mt-1 flex flex-wrap gap-1">
                        {connection.insecureTls ? (
                          <span className="es-status-badge rounded-sm bg-warning-soft px-1.5 py-px text-[9px] font-medium text-warning">
                            自签名 TLS
                          </span>
                        ) : null}
                        {sshProfile ? (
                          <span className="es-status-badge rounded-sm bg-info-soft px-1.5 py-px text-[9px] font-medium text-info">
                            SSH 通道
                          </span>
                        ) : null}
                      </div>
                    ) : null}
                    <div className="mt-2 flex justify-end gap-0.5 border-t border-border pt-1.5">
                      <Button
                        variant="ghost"
                        size="sm"
                        className="px-2 text-[10px] text-sidebar-foreground"
                        aria-label="测试"
                        disabled={isTesting}
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onTestConnection(connection);
                        }}
                      >
                        <Zap className="mr-1 h-3.5 w-3.5" />
                        {isTesting ? "测试中" : "测试"}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        className="w-7 px-0 text-sidebar-foreground"
                        title="编辑"
                        aria-label="编辑"
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onEditConnection(connection);
                        }}
                      >
                        <Pencil className="h-3.5 w-3.5" />
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        className="w-7 px-0 text-destructive hover:bg-destructive-soft hover:text-destructive"
                        title="删除"
                        aria-label="删除"
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onDeleteConnection(connection);
                        }}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
