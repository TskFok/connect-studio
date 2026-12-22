import { useEffect, useState, type ReactNode } from "react";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { getSessionInfoCached } from "../../services/tauriCommands";
import type { DatabaseType, SessionInfo } from "../../types";
import { toast } from "../../utils/toast";

interface SessionLabels {
  /** 入口按钮的悬停说明。 */
  summary: string;
  version: string;
  hostname: string;
  readOnly: string;
  timeoutHelp: string;
  timeZone: string;
  database: string;
  connectionId: string;
}

const MYSQL_LABELS: SessionLabels = {
  summary: "查看 @@version、连接 ID、@@read_only 等",
  version: "@@version",
  hostname: "@@hostname",
  readOnly: "@@read_only",
  timeoutHelp: "MySQL: max_execution_time；MariaDB: max_statement_time",
  timeZone: "@@time_zone",
  database: "DATABASE()",
  connectionId: "CONNECTION_ID()",
};

const LABELS: Partial<Record<DatabaseType, SessionLabels>> = {
  postgres: {
    summary: "查看 PostgreSQL 版本、连接 ID、只读状态等",
    version: "version()",
    hostname: "server_host",
    readOnly: "transaction_read_only",
    timeoutHelp: "PostgreSQL 当前返回 0（未配置客户端侧统一超时）",
    timeZone: "TimeZone",
    database: "current_schema",
    connectionId: "pg_backend_pid()",
  },
  sqlite: {
    summary: "查看 SQLite 版本、只读状态、database 等",
    version: "sqlite_version()",
    hostname: "local",
    readOnly: "read_only",
    timeoutHelp: "SQLite 当前返回 0（未配置统一超时）",
    timeZone: "local",
    database: "database",
    connectionId: "connection_id",
  },
  clickhouse: {
    summary: "查看 ClickHouse 版本、主机、当前 database、时区等",
    version: "version()",
    hostname: "hostName()",
    readOnly: "readonly setting",
    timeoutHelp: "ClickHouse 首版返回 0；查询结果通过 max_result_rows 限制",
    timeZone: "timezone()",
    database: "currentDatabase()",
    connectionId: "无连接 ID",
  },
};

export function sessionLabels(
  databaseType: DatabaseType | undefined
): SessionLabels {
  return (databaseType && LABELS[databaseType]) || MYSQL_LABELS;
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[11rem_1fr] border-0 border-b border-solid border-border last:border-b-0">
      <dt className="break-words bg-surface-subtle px-3 py-2 text-muted-foreground">
        {label}
      </dt>
      <dd className="m-0 min-w-0 break-words px-3 py-2">{children}</dd>
    </div>
  );
}

/** 展示当前会话的服务端信息；每次打开或切换连接时重新获取。 */
export function SessionInfoDialog({
  connId,
  database,
  databaseType,
  onClose,
}: {
  connId: string;
  database: string;
  databaseType: DatabaseType | undefined;
  onClose: () => void;
}) {
  const labels = sessionLabels(databaseType);
  const [info, setInfo] = useState<SessionInfo | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setInfo(null);
    void getSessionInfoCached(connId, database, { force: true })
      .then((next) => {
        if (!cancelled) setInfo(next);
      })
      .catch((error: unknown) => {
        if (!cancelled) toast.error(String(error));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [connId, database]);

  return (
    <WorkspaceDialog
      open
      title="会话信息"
      panelClassName="max-w-xl"
      onClose={onClose}
    >
      {info ? (
        <dl className="m-0 overflow-hidden rounded-md border border-solid border-border text-xs leading-5">
          <Row label={labels.version}>{info.version}</Row>
          <Row label={labels.hostname}>{info.hostname}</Row>
          <Row label={labels.readOnly}>
            {info.server_read_only ? "是" : "否"}
          </Row>
          <Row label="SHOW GRANTS（可写）">
            {info.grant_write_capable
              ? "是（含 DML/DDL 等）"
              : "否（仅 SELECT/USAGE 等，界面已按只读灰显）"}
          </Row>
          <Row label="会话查询超时 (ms)">
            {info.max_execution_time_ms}
            <span className="ml-1.5 text-muted-foreground">
              {labels.timeoutHelp}
            </span>
          </Row>
          <Row label={labels.timeZone}>{info.time_zone}</Row>
          <Row label={labels.database}>{info.database ?? "—"}</Row>
          <Row label={labels.connectionId}>{info.connection_id}</Row>
        </dl>
      ) : (
        <div role="status" className="p-6 text-center text-muted-foreground">
          {loading ? "加载中..." : "暂无数据"}
        </div>
      )}
    </WorkspaceDialog>
  );
}
