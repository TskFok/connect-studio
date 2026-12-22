import {
  ArrowLeft,
  CirclePlus,
  PanelLeftClose,
  Pencil,
  Trash2,
  Zap,
} from "lucide-react";
import type { ConnectionProfile, SshProfile } from "../../types/connections";
import { Button } from "@/components/ui/button";

export type ConnectionsSidebarPanelProps = {
  connections: ConnectionProfile[];
  currentConnectionId: string | null;
  testingConnectionId: string | null;
  getSshProfileForConnection: (connection: ConnectionProfile) => SshProfile | null;
  onCreateConnection: () => void;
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
  onOpenConnection,
  onTestConnection,
  onEditConnection,
  onDeleteConnection,
  onBackToDataHome,
  onClose,
  closeTitle = "隐藏侧边栏",
  className = "flex h-full min-h-0 flex-col overflow-hidden",
}: ConnectionsSidebarPanelProps) {

  return (
    <div className={className}>
      <div className="flex flex-col gap-1 empty:hidden">
        {onBackToDataHome ? (
          <Button
            variant="ghost"
            size="compact-sm"
            className="cs-side-pill mb-1 w-full justify-start"
            onClick={onBackToDataHome}
          >
            <ArrowLeft />
            返回数据工作台
          </Button>
        ) : null}
        {onClose ? (
          <Button
            variant="ghost"
            size="compact-icon"
            className="self-end"
            title={closeTitle}
            aria-label={closeTitle}
            onClick={onClose}
          >
            <PanelLeftClose />
          </Button>
        ) : null}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-1">
        <Button
          size="compact"
          className="mb-2 w-full justify-start"
          onClick={onCreateConnection}
        >
          <CirclePlus />
          新建连接
        </Button>
        <p className="mt-2 px-1 text-[11px] font-semibold text-muted-foreground">已保存连接</p>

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
                    aria-current={isCurrent ? "true" : undefined}
                    className={`es-sidebar-pill cursor-pointer rounded-md p-2 text-xs${isCurrent ? " is-on" : ""}`}
                    onClick={() => onOpenConnection(connection.id)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        onOpenConnection(connection.id);
                      }
                    }}
                  >
                    <p className="truncate text-[13px] font-medium leading-snug">{connection.name}</p>
                    <p className="mt-1 truncate font-mono text-[10px] text-muted-foreground">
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
                        size="compact-sm"
                        className="px-2 text-[10px] text-sidebar-foreground"
                        aria-label="测试"
                        disabled={isTesting}
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onTestConnection(connection);
                        }}
                      >
                        <Zap />
                        {isTesting ? "测试中" : "测试"}
                      </Button>
                      <Button
                        variant="ghost"
                        size="compact-sm"
                        className="w-7 px-0 text-sidebar-foreground"
                        title="编辑"
                        aria-label="编辑"
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onEditConnection(connection);
                        }}
                      >
                        <Pencil />
                      </Button>
                      <Button
                        variant="ghost"
                        size="compact-sm"
                        className="w-7 px-0 text-destructive hover:bg-destructive-soft hover:text-destructive"
                        title="删除"
                        aria-label="删除"
                        onKeyDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          onDeleteConnection(connection);
                        }}
                      >
                        <Trash2 />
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
