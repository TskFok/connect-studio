import {
  Info,
  Loader2,
  Trash2,
  TriangleAlert,
  type LucideIcon,
} from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Badge, type BadgeProps } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Progress } from "@/components/ui/progress";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { cn } from "@/lib/utils";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type {
  CompareEndpointInfo,
  DatabaseSyncExecutionResult,
  DatabaseSyncOperation,
  DatabaseSyncOperationKind,
  DatabaseSyncProgress,
  DatabaseSyncPreview,
  DatabaseSyncRisk,
} from "../../types";
import { formatSyncRisk } from "../../utils/databaseSync";
import {
  databaseSyncProgressPercent,
  formatDatabaseSyncProgress,
} from "../../utils/databaseSyncProgress";
import { Pagination } from "../common/Pagination";
import { SqlBlock } from "../common/SqlBlock";
import { StatusMessage } from "./StatusMessage";
import { SummaryStats } from "./SummaryStats";

export interface DatabaseSyncPreviewModalProps {
  open: boolean;
  source: CompareEndpointInfo;
  target: CompareEndpointInfo;
  preview: DatabaseSyncPreview | null;
  executionResult: DatabaseSyncExecutionResult | null;
  executing: boolean;
  progress: DatabaseSyncProgress | null;
  executionLocked: boolean;
  onBack: () => void;
  onConfirm: () => void;
  onRecompare: () => void;
}

const ACKNOWLEDGEMENT_LABEL =
  "我已检查以上 SQL，并理解已成功执行的 DDL 可能无法自动回滚";

const OPERATION_KIND_LABELS: Record<DatabaseSyncOperationKind, string> = {
  create_table: "创建表",
  add_column: "新增字段",
  alter_column: "修改字段",
  replace_primary_key: "替换主键",
  drop_column: "删除字段",
  drop_table: "删除表",
  update_comment: "更新注释",
};

const RISK_BADGES: Record<
  DatabaseSyncRisk,
  { variant: BadgeProps["variant"]; icon: LucideIcon; iconClassName: string }
> = {
  normal: { variant: "outline", icon: Info, iconClassName: "text-info" },
  high: {
    variant: "warning",
    icon: TriangleAlert,
    iconClassName: "text-warning",
  },
  destructive: {
    variant: "destructive",
    icon: Trash2,
    iconClassName: "text-destructive",
  },
};

function RiskBadge({ risk }: { risk: DatabaseSyncRisk }) {
  const { variant, icon: Icon, iconClassName } = RISK_BADGES[risk];
  return (
    <Badge variant={variant} className="gap-1">
      <Icon
        className={cn("h-3 w-3", iconClassName)}
        data-testid={`database-sync-risk-${risk}-icon`}
        aria-hidden="true"
      />
      {formatSyncRisk(risk)}
    </Badge>
  );
}

function operationLabel(operation: DatabaseSyncOperation): string {
  return `${operation.table_name} / ${OPERATION_KIND_LABELS[operation.kind]}`;
}

const SYNC_PAGE_SIZE = 20;

function PagedItems<T>({
  items,
  label,
  resetKey,
  children,
}: {
  items: T[];
  label: string;
  resetKey: unknown;
  children: (pageItems: T[]) => ReactNode;
}) {
  const [page, setPage] = useState(1);
  const lastPage = Math.max(1, Math.ceil(items.length / SYNC_PAGE_SIZE));
  const current = Math.min(page, lastPage);

  useEffect(() => setPage(1), [resetKey]);
  useEffect(() => setPage((value) => Math.min(value, lastPage)), [lastPage]);

  return (
    <>
      {children(
        items.slice((current - 1) * SYNC_PAGE_SIZE, current * SYNC_PAGE_SIZE)
      )}
      {items.length > SYNC_PAGE_SIZE && (
        <Pagination
          label={`${label}分页`}
          unit="项"
          page={current}
          pageSize={SYNC_PAGE_SIZE}
          total={items.length}
          onChange={setPage}
        />
      )}
    </>
  );
}

/** 逐项分隔的纯列表；`bordered` 用于不在提示条内的列表。 */
function ItemList({
  items,
  bordered = false,
}: {
  items: { key: string | number; content: ReactNode }[];
  bordered?: boolean;
}) {
  return (
    <ul
      className={cn(
        "m-0 list-none p-0",
        bordered && "rounded-md border border-solid border-border"
      )}
    >
      {items.map(({ key, content }) => (
        <li
          key={key}
          className={cn(
            "border-0 border-b border-solid border-border py-2 [overflow-wrap:anywhere] last:border-b-0",
            bordered && "px-3"
          )}
        >
          {content}
        </li>
      ))}
    </ul>
  );
}

/** 被阻塞或跳过的项目：表名、内容与原因，附恢复办法。 */
function SkippedList({
  items,
  label,
  resetKey,
  recovery,
}: {
  items: { table_name: string; summary: string; reason: string }[];
  label: string;
  resetKey: unknown;
  recovery: string;
}) {
  return (
    <>
      <PagedItems items={items} label={label} resetKey={resetKey}>
        {(pageItems) => (
          <ItemList
            items={pageItems.map((item, index) => ({
              key: index,
              content: (
                <>
                  <strong className="font-semibold text-foreground">
                    {item.table_name}
                  </strong>
                  <div className="text-foreground">{item.summary}</div>
                  <div className="text-xs">{item.reason}</div>
                </>
              ),
            }))}
          />
        )}
      </PagedItems>
      <p className="mb-0 mt-2 text-xs">{recovery}</p>
    </>
  );
}

/** 分区标题，右侧可附数量。 */
function SectionHeading({
  title,
  extra,
}: {
  title: string;
  extra?: string;
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
      <h3 className="m-0 text-[length:inherit] font-semibold">{title}</h3>
      {extra ? (
        <span className="text-xs text-muted-foreground">{extra}</span>
      ) : null}
    </div>
  );
}

function completedOperationCount(result: DatabaseSyncExecutionResult): number {
  return new Set(
    result.completed_statements.map((statement) => statement.operation_id)
  ).size;
}

function executionStatusMessage(result: DatabaseSyncExecutionResult): string {
  const statementCount = result.completed_statements.length;
  if (result.status === "succeeded") {
    return `数据库结构同步成功，已完成 ${completedOperationCount(result)} 个操作，共 ${statementCount} 条语句`;
  }
  if (result.status === "partially_succeeded") {
    return `数据库结构同步部分完成，已执行 ${statementCount} 条语句`;
  }
  return "数据库结构同步失败，尚未成功执行语句";
}

function OperationCard({ operation }: { operation: DatabaseSyncOperation }) {
  const kindLabel = OPERATION_KIND_LABELS[operation.kind];

  return (
    <article
      className="flex min-w-0 flex-col gap-2 rounded-md border border-solid border-border p-3"
      aria-label={`${operation.table_name} ${kindLabel} ${formatSyncRisk(operation.risk)}`}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <strong className="min-w-0 font-semibold [overflow-wrap:anywhere]">
          {operation.table_name}
        </strong>
        <div className="flex gap-1">
          <Badge variant="outline">{kindLabel}</Badge>
          <RiskBadge risk={operation.risk} />
        </div>
      </div>
      <p className="m-0 text-muted-foreground">{operation.summary}</p>
      {operation.sql.map((sql, statementIndex) => (
        <SqlBlock key={`${operation.id}-${statementIndex}`} sql={sql} />
      ))}
    </article>
  );
}

function PreviewContent({ preview }: { preview: DatabaseSyncPreview }) {
  const { summary } = preview;

  return (
    <>
      <div className="flex items-start justify-between gap-3">
        <SummaryStats
          label="同步计划摘要"
          items={[
            { title: "已选择表", value: summary.selected_tables },
            { title: "可执行操作", value: summary.executable_operations },
            { title: "高风险", value: summary.high_risk_operations },
            { title: "删除", value: summary.destructive_operations },
            { title: "已跳过", value: summary.skipped_items },
            { title: "阻塞", value: summary.blockers },
          ]}
        />
        <Badge variant="outline" className="shrink-0 font-mono">
          计划 {preview.plan_fingerprint.slice(0, 12)}
        </Badge>
      </div>

      <Alert variant="warning" title="DDL 不保证整批回滚">
        执行遇到首个失败时会立即停止；此前已成功执行的 DDL 可能无法自动回滚。
      </Alert>

      {preview.blockers.length > 0 ? (
        <section aria-label="阻塞项目">
          <Alert variant="destructive" title="无法自动同步">
            <SkippedList
              items={preview.blockers}
              label="阻塞项目"
              resetKey={preview.plan_fingerprint}
              recovery="请返回对比结果，取消选择被阻塞的表，再重新生成预览。"
            />
          </Alert>
        </section>
      ) : !preview.can_execute ? (
        <Alert variant="destructive" title="当前计划不可执行">
          请返回调整选择或删除设置，然后重新生成预览。
        </Alert>
      ) : preview.operations.length === 0 ? (
        <Alert title="没有可执行操作">
          请返回调整选择或删除设置，然后重新生成预览。
        </Alert>
      ) : null}

      {preview.skipped_items.length > 0 ? (
        <section aria-label="已跳过项目">
          <Alert title={`已跳过 ${preview.skipped_items.length} 项`}>
            <SkippedList
              items={preview.skipped_items}
              label="已跳过项目"
              resetKey={preview.plan_fingerprint}
              recovery="如需同步删除，请返回并开启删除操作后重新预览。"
            />
          </Alert>
        </section>
      ) : null}

      <section aria-label="同步操作" className="flex min-w-0 flex-col gap-3">
        <SectionHeading
          title="按执行顺序预览 SQL"
          extra={`${preview.operations.length} 个操作`}
        />
        <PagedItems
          items={preview.operations}
          label="同步操作"
          resetKey={preview.plan_fingerprint}
        >
          {(items) =>
            items.map((operation) => (
              <OperationCard key={operation.id} operation={operation} />
            ))
          }
        </PagedItems>
      </section>
    </>
  );
}

function CleanupWarning({ errors }: { errors: string[] }) {
  if (errors.length === 0) return null;
  return (
    <Alert variant="warning" title="连接清理警告">
      <ItemList
        items={errors.map((error, index) => ({ key: index, content: error }))}
      />
    </Alert>
  );
}

function ExecutionResultContent({
  preview,
  result,
}: {
  preview: DatabaseSyncPreview | null;
  result: DatabaseSyncExecutionResult;
}) {
  const operationIndex = useMemo(
    () =>
      new Map(
        preview?.operations.map((operation) => [operation.id, operation])
      ),
    [preview?.operations]
  );
  const completedCount = result.completed_statements.length;
  const failedOperation = result.failed
    ? operationIndex.get(result.failed.operation_id)
    : undefined;
  const failedOperationCompletedCount = result.failed
    ? result.completed_statements.filter(
        (statement) => statement.operation_id === result.failed?.operation_id
      ).length
    : 0;
  const pendingOperationIds = useMemo(
    () =>
      result.pending_operation_ids.filter(
        (id) => id !== result.failed?.operation_id
      ),
    [result]
  );

  if (result.status === "succeeded") {
    return (
      <>
        <StatusMessage
          tone="success"
          title="数据库结构已同步"
          description={`已完成 ${completedOperationCount(result)} 个操作（${completedCount} 条语句）`}
        />
        <CleanupWarning errors={result.cleanup_errors} />
      </>
    );
  }

  const failedStatementNumber = completedCount + 1;
  const failedSqlNumber = (result.failed?.statement_index ?? 0) + 1;
  const failedOperationRemainingCount = result.failed
    ? Math.max(
        0,
        (failedOperation?.sql.length ?? 0) - result.failed.statement_index - 1
      )
    : 0;
  const partial = result.status === "partially_succeeded";

  return (
    <>
      <StatusMessage
        tone={partial ? "warning" : "error"}
        title={partial ? "同步部分完成" : "同步执行失败"}
        description={`已执行 ${completedCount} 条语句`}
      />

      {completedCount > 0 ? (
        <section
          aria-label="已成功执行的语句"
          className="flex min-w-0 flex-col gap-2"
        >
          <SectionHeading title="已成功执行的语句" />
          <PagedItems
            items={result.completed_statements}
            label="已成功执行的语句"
            resetKey={result}
          >
            {(items) => (
              <ItemList
                bordered
                items={items.map((statement, index) => {
                  const operation = operationIndex.get(statement.operation_id);
                  const name = operation
                    ? operationLabel(operation)
                    : statement.operation_id;
                  return {
                    key: index,
                    content: `${name} / 第 ${statement.statement_index + 1} 条 SQL`,
                  };
                })}
              />
            )}
          </PagedItems>
        </section>
      ) : null}

      {result.failed ? (
        <Alert
          variant="destructive"
          title={`执行在第 ${failedStatementNumber} 条语句停止`}
        >
          <div className="flex min-w-0 flex-col gap-1">
            <strong className="font-semibold text-foreground">
              失败操作：
              {failedOperation
                ? operationLabel(failedOperation)
                : result.failed.operation_id}
            </strong>
            <span>操作内第 {failedSqlNumber} 条 SQL</span>
            {failedOperationCompletedCount > 0 ? (
              <span>该操作已完成 {failedOperationCompletedCount} 条 SQL</span>
            ) : null}
            {failedOperationRemainingCount > 0 ? (
              <span>
                该操作另有 {failedOperationRemainingCount} 条 SQL 未执行
              </span>
            ) : null}
            <SqlBlock
              sql={result.failed.error}
              className="max-h-40 overflow-y-auto"
            />
          </div>
        </Alert>
      ) : null}

      <section aria-label="未执行操作" className="flex min-w-0 flex-col gap-2">
        <SectionHeading title={`未执行 ${pendingOperationIds.length} 个操作`} />
        <PagedItems
          items={pendingOperationIds}
          label="未执行操作"
          resetKey={result}
        >
          {(items) =>
            items.length > 0 ? (
              <ItemList
                bordered
                items={items.map((id) => {
                  const operation = operationIndex.get(id);
                  return {
                    key: id,
                    content: operation ? operationLabel(operation) : id,
                  };
                })}
              />
            ) : null
          }
        </PagedItems>
      </section>

      <Alert title="旧计划不能直接重试">
        请重新对比目标端的真实结构，再生成新的同步预览。
      </Alert>
      <CleanupWarning errors={result.cleanup_errors} />
    </>
  );
}

export function DatabaseSyncPreviewModal({
  open,
  source,
  target,
  preview,
  executionResult,
  executing,
  progress,
  executionLocked,
  onBack,
  onConfirm,
  onRecompare,
}: DatabaseSyncPreviewModalProps) {
  const confirmationKey = preview
    ? JSON.stringify([
        source.connection_id,
        source.database,
        target.connection_id,
        target.database,
        preview.plan_fingerprint,
      ])
    : null;
  const [acknowledgedKey, setAcknowledgedKey] = useState<string | null>(null);
  const [confirmRequestedKey, setConfirmRequestedKey] = useState<string | null>(
    null
  );
  const recompareButtonRef = useRef<HTMLButtonElement>(null);

  useLayoutEffect(() => {
    if (!open || executionResult) {
      setAcknowledgedKey(null);
      setConfirmRequestedKey(null);
    }
  }, [executionResult, open]);

  useEffect(() => {
    if (open && executionResult && !executing) {
      recompareButtonRef.current?.focus();
    }
  }, [executionResult, executing, open]);

  useEffect(() => {
    if (!executing) setConfirmRequestedKey(null);
  }, [executing]);

  const destructive = useMemo(
    () =>
      preview?.operations.some(
        (operation) => operation.risk === "destructive"
      ) ?? false,
    [preview]
  );
  const acknowledged =
    confirmationKey !== null && acknowledgedKey === confirmationKey;
  const confirmRequested =
    confirmationKey !== null && confirmRequestedKey === confirmationKey;
  const confirmDisabled =
    executing ||
    executionLocked ||
    confirmRequested ||
    !preview?.can_execute ||
    preview.operations.length === 0 ||
    !acknowledged;
  const canAcknowledge =
    open &&
    !executionResult &&
    Boolean(preview?.can_execute && preview.operations.length > 0);
  const confirmLabel = destructive ? "确认并执行删除同步" : "确认执行";
  const progressPercent = databaseSyncProgressPercent(progress);
  const progressMessage = formatDatabaseSyncProgress(progress);
  const handleCancel = () => {
    if (executing) return;
    if (executionResult) {
      onRecompare();
    } else {
      onBack();
    }
  };
  const handleConfirm = () => {
    if (confirmDisabled || !confirmationKey) return;
    setConfirmRequestedKey(confirmationKey);
    onConfirm();
  };

  return (
    <WorkspaceDialog
      open={open}
      title={executionResult ? "同步执行结果" : "同步 SQL 预览"}
      onClose={handleCancel}
      dismissible={!executing}
      closeLabel={executionResult ? "关闭结果并重新对比" : "关闭同步预览"}
      panelClassName="max-w-[960px]"
      footer={
        executionResult ? (
          <Button
            ref={recompareButtonRef}
            onClick={onRecompare}
            disabled={executing}
          >
            重新对比
          </Button>
        ) : (
          <>
            <Button variant="outline" onClick={onBack} disabled={executing}>
              返回对比结果
            </Button>
            <Button
              variant={destructive ? "destructive" : "default"}
              className="min-w-[168px]"
              aria-busy={executing}
              onClick={handleConfirm}
              disabled={confirmDisabled}
            >
              {executing ? (
                <Loader2
                  className="animate-spin"
                  data-testid="database-sync-execution-loading-icon"
                  aria-hidden="true"
                />
              ) : null}
              {executing ? "正在执行同步" : confirmLabel}
            </Button>
          </>
        )
      }
    >
      <div className="relative flex min-w-0 flex-col gap-4 text-[length:var(--cs-font-size-base)] leading-6">
        {!executing ? (
          <div
            className="sr-only"
            role="status"
            aria-live="polite"
            aria-atomic="true"
          >
            {executionResult ? executionStatusMessage(executionResult) : ""}
          </div>
        ) : null}
        <header className="sticky top-0 z-[2] flex flex-wrap items-center justify-between gap-x-4 gap-y-1 rounded-md border border-solid border-border bg-surface-subtle px-3 py-2">
          <strong className="min-w-0 font-semibold [overflow-wrap:anywhere]">
            {source.connection_name} / {source.database} →{" "}
            {target.connection_name} / {target.database}
          </strong>
          <span className="text-xs text-muted-foreground">
            目标数据库：{target.database}
          </span>
        </header>

        {executing ? (
          <section
            className="flex flex-col gap-1 rounded-md border border-solid border-border bg-surface-subtle px-3 py-2"
            aria-label="同步执行进度"
            role="status"
            aria-live="polite"
            aria-atomic="true"
          >
            <Progress label="数据库结构同步进度" percent={progressPercent} />
            <span className="text-xs text-muted-foreground">
              {progressMessage}
            </span>
          </section>
        ) : null}

        {executionResult ? (
          <ExecutionResultContent preview={preview} result={executionResult} />
        ) : preview ? (
          <>
            {executionLocked && !executing ? (
              <Alert title="上一同步请求仍在处理中">
                等待上一请求完成后，才能执行新的同步计划。
              </Alert>
            ) : null}
            <PreviewContent preview={preview} />
          </>
        ) : (
          <Alert title="同步预览尚未生成">
            请返回对比结果并重新生成同步预览。
          </Alert>
        )}

        {canAcknowledge ? (
          <div className="flex flex-col gap-3">
            {destructive ? (
              <Alert
                variant="destructive"
                title="删除操作不可由本工具自动恢复"
              >
                请确认目标端表或字段可以永久删除，并已自行准备必要的备份。
              </Alert>
            ) : null}
            <Checkbox
              checked={acknowledged}
              disabled={executing}
              onChange={(event) =>
                setAcknowledgedKey(
                  event.target.checked ? confirmationKey : null
                )
              }
            >
              {ACKNOWLEDGEMENT_LABEL}
            </Checkbox>
          </div>
        ) : null}
      </div>
    </WorkspaceDialog>
  );
}
