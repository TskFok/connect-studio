import { useState, type ReactNode } from "react";
import { CircleAlert, CircleCheck, Loader2, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import type { DatabaseType, PreviewSqlFileImportResult } from "../../types";
import {
  buildExportSqlDescription,
  buildImportSqlConfirmText,
  buildImportTransactionalOptionHint,
  supportsTransactionalSqlImport,
} from "../../utils/sqlFileIoUi";

export interface SqlFileNotice {
  variant: "success" | "warning" | "error";
  title: string;
  content: string;
}

const NOTICE_ICONS = {
  success: <CircleCheck className="text-success" />,
  warning: <TriangleAlert className="text-warning" />,
  error: <CircleAlert className="text-destructive" />,
};

/** 展示导入导出的结果或错误，由用户确认后关闭。 */
export function SqlFileNoticeDialog({
  notice: { variant, title, content },
  onClose,
}: {
  notice: SqlFileNotice;
  onClose: () => void;
}) {
  return (
    <WorkspaceDialog
      open
      title={title}
      panelClassName="max-w-xl"
      onClose={onClose}
      onConfirm={onClose}
      footer={<Button onClick={onClose}>知道了</Button>}
    >
      <div className="flex items-start gap-3 [&>svg]:mt-0.5 [&>svg]:h-5 [&>svg]:w-5 [&>svg]:shrink-0">
        {NOTICE_ICONS[variant]}
        <div className="min-w-0 flex-1 whitespace-pre-wrap leading-6 [overflow-wrap:anywhere]">
          {content}
        </div>
      </div>
    </WorkspaceDialog>
  );
}

/** 任务执行中的进度弹窗，只能通过取消按钮结束。 */
export function SqlTaskProgressDialog({
  title,
  description,
  percent,
  detail,
  waitingText,
  cancelLabel,
  canceling,
  onCancel,
}: {
  title: string;
  description: string;
  /** 未知进度时不传，显示等待状态。 */
  percent?: number;
  detail?: ReactNode;
  waitingText: string;
  cancelLabel: string;
  canceling: boolean;
  onCancel: () => void;
}) {
  return (
    <WorkspaceDialog
      open
      title={title}
      panelClassName="max-w-lg"
      dismissible={false}
      onClose={() => undefined}
      footer={
        <Button variant="destructive" disabled={canceling} onClick={onCancel}>
          {canceling ? <Loader2 className="animate-spin" /> : null}
          {cancelLabel}
        </Button>
      }
    >
      <p className="mb-3 mt-0 text-muted-foreground">{description}</p>
      {percent === undefined ? (
        <div role="status" className="flex flex-col items-center gap-2 p-4">
          <Loader2
            className="h-5 w-5 animate-spin text-primary"
            aria-hidden="true"
          />
          {canceling ? null : waitingText}
        </div>
      ) : (
        <>
          <div className="flex items-center gap-3">
            <div
              role="progressbar"
              aria-label={title}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={percent}
              className="h-2 flex-1 overflow-hidden rounded-full bg-surface-muted"
            >
              <div
                className="h-full rounded-full bg-primary transition-[width]"
                style={{ width: `${percent}%` }}
              />
            </div>
            <span className="w-10 text-right text-xs tabular-nums">
              {percent}%
            </span>
          </div>
          {detail ? (
            <p className="mb-0 mt-2 text-xs text-muted-foreground">{detail}</p>
          ) : null}
        </>
      )}
    </WorkspaceDialog>
  );
}

/** 导入前列出文件中的高危语句，要求再次确认。 */
export function DangerousImportDialog({
  database,
  preview: { dangerous_statements: statements, dangerous_statements_total },
  onConfirm,
  onCancel,
}: {
  database: string;
  preview: PreviewSqlFileImportResult;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const hiddenCount = dangerous_statements_total - statements.length;
  return (
    <ConfirmDialog
      open
      title="确认执行高危语句"
      confirmLabel="仍要导入"
      destructive
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      <p className="m-0">
        SQL 文件中包含可能造成数据或整库不可恢复丢失的语句，是否仍要导入「
        {database}」？
      </p>
      <ul className="m-0 max-h-56 overflow-auto pl-5 font-mono text-xs">
        {statements.map(({ statement_index, statement_preview }) => (
          <li key={statement_index} className="break-all">
            第 {statement_index} 条/批：{statement_preview}
          </li>
        ))}
      </ul>
      {hiddenCount > 0 ? (
        <p className="m-0 text-xs text-muted-foreground">
          另有 {hiddenCount} 条高危语句未展开显示。
        </p>
      ) : null}
    </ConfirmDialog>
  );
}

/** 开始导入前的最后确认，可选择是否整体回滚。 */
export function ImportConfirmDialog({
  database,
  databaseType,
  onConfirm,
  onCancel,
}: {
  database: string;
  databaseType: DatabaseType | undefined;
  onConfirm: (transactional: boolean) => void;
  onCancel: () => void;
}) {
  const supported = supportsTransactionalSqlImport(databaseType);
  const [checked, setChecked] = useState(false);
  const transactional = supported && checked;
  return (
    <ConfirmDialog
      open
      title="确认导入 SQL 文件"
      confirmLabel="开始导入"
      destructive
      onConfirm={() => onConfirm(transactional)}
      onCancel={onCancel}
    >
      <p className="m-0">导入目标：{database}</p>
      <div className="whitespace-pre-wrap">
        {buildImportSqlConfirmText(databaseType, transactional)}
      </div>
      <Checkbox
        checked={transactional}
        disabled={!supported}
        onChange={(event) => setChecked(event.target.checked)}
      >
        失败或中断时整体回滚
      </Checkbox>
      <p className="m-0 text-xs text-muted-foreground">
        {buildImportTransactionalOptionHint(databaseType, transactional)}
      </p>
    </ConfirmDialog>
  );
}

export interface ExportOptions {
  includeData: boolean;
  /** 输入框原文，提交时由 parseMaxRows 规整。 */
  maxRows: string;
}

const DEFAULT_MAX_ROWS = 100_000;

export const DEFAULT_EXPORT_OPTIONS: ExportOptions = {
  includeData: false,
  maxRows: String(DEFAULT_MAX_ROWS),
};

export function parseMaxRows(text: string): number {
  const rows = Math.round(Number(text));
  if (!text.trim() || !Number.isFinite(rows)) return DEFAULT_MAX_ROWS;
  return Math.min(1_000_000, Math.max(1, rows));
}

/** 选择导出内容。table 未提供时导出整个数据库。 */
export function ExportOptionsDialog({
  database,
  table,
  databaseType,
  options,
  busy,
  onChange,
  onConfirm,
  onCancel,
}: {
  database: string;
  table: string | undefined;
  databaseType: DatabaseType | undefined;
  options: ExportOptions;
  /** 正在选择保存路径。 */
  busy: boolean;
  onChange: (options: ExportOptions) => void;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const wholeDatabase = table === undefined;
  return (
    <WorkspaceDialog
      open
      title={wholeDatabase ? `导出数据库「${database}」` : `导出表「${table}」`}
      panelClassName="max-w-lg"
      dismissible={!busy}
      onClose={onCancel}
      onConfirm={onConfirm}
      confirmDisabled={busy}
      footer={
        <>
          <Button variant="outline" disabled={busy} onClick={onCancel}>
            取消
          </Button>
          <Button disabled={busy} onClick={onConfirm}>
            {busy ? <Loader2 className="animate-spin" /> : null}
            选择保存路径
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <p className="m-0 text-xs text-muted-foreground">
          {wholeDatabase
            ? buildExportSqlDescription(databaseType)
            : "将表结构保存为 SQL 文件，可同时导出数据。"}
        </p>
        <Checkbox
          checked={options.includeData}
          onChange={(event) =>
            onChange({ ...options, includeData: event.target.checked })
          }
        >
          {databaseType === "clickhouse"
            ? "同时导出表数据（INSERT ... FORMAT Values）"
            : "同时导出表数据（INSERT）"}
        </Checkbox>
        <FormField label={wholeDatabase ? "每表最多行数" : "最多导出行数"}>
          {(control) => (
            <Input
              {...control}
              type="number"
              size="compact"
              className="w-40"
              min={1}
              max={1_000_000}
              step={1}
              disabled={!options.includeData}
              value={options.maxRows}
              onChange={(event) =>
                onChange({ ...options, maxRows: event.target.value })
              }
              onBlur={() =>
                onChange({
                  ...options,
                  maxRows: String(parseMaxRows(options.maxRows)),
                })
              }
            />
          )}
        </FormField>
      </div>
    </WorkspaceDialog>
  );
}
