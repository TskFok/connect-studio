import { Fragment, useEffect, useState } from "react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  dataTaskErrorMessage,
  getDataTaskDiff,
} from "../../services/dataTasks";
import { formatDataCount } from "../../utils/dataTaskProgress";
import { useConnectionStore } from "../../stores/connectionStore";
import { DataTable, type DataColumn } from "../common/DataTable";
import { OptionSelect } from "@/components/ui/option-select";
import { SqlBlock } from "../common/SqlBlock";
import { TaskSection } from "./TaskSection";
import type {
  DataDiffPage,
  DataEndpoint,
  DataTaskPreview,
  DataValuePreview,
  TableMapping,
} from "../../types/dataTasks";
import {
  TARGET_SCOPE_RISK,
  EMPTY_SOURCE_RISK,
  requiredPreviewConfirmations,
  dataTaskModeLabels,
} from "../../utils/dataTaskCapabilities";
function displayValue(value: DataValuePreview | null): string {
  if (!value) return "（不存在）";
  return `${value.value_type}: ${value.display}${value.truncated ? `（已截断，原始 ${formatDataCount(value.original_bytes)} 字节）` : ""}`;
}
function formatTimestamp(value: string): string {
  return new Date(Number(value)).toLocaleString("zh-CN", { hour12: false });
}
type DiffRow = DataDiffPage["items"][number] & { row_id: string };
const operationLabels: Record<DiffRow["operation"], string> = {
  insert: "新增",
  update: "修改",
  delete: "删除",
  retain: "保留",
};
const diffColumns: DataColumn<DiffRow>[] = [
  {
    key: "operation",
    title: "操作",
    width: 72,
    render: (row) => operationLabels[row.operation],
  },
  {
    key: "key",
    title: "定位键",
    width: 240,
    render: (row) => (
      <div className="[overflow-wrap:anywhere]">
        {row.key.map((value) => displayValue(value)).join(" / ")}
      </div>
    ),
  },
  {
    key: "changes",
    title: "字段变化",
    render: (row) =>
      row.changes.map((change) => (
        <div key={change.column} className="[overflow-wrap:anywhere]">
          {change.column}：{displayValue(change.old)} →{" "}
          {displayValue(change.new)}
        </div>
      )),
  },
];
export function DataTaskPreviewView({
  preview,
  accepted,
  onAcceptedChange,
  showDiff = true,
  mappings,
}: {
  preview: DataTaskPreview;
  accepted: string[];
  onAcceptedChange: (ids: string[]) => void;
  showDiff?: boolean;
  mappings?: TableMapping[];
}) {
  const connections = useConnectionStore((state) => state.savedConnections);
  const [tableId, setTableId] = useState(preview.tables[0]?.table_id);
  const [page, setPage] = useState<DataDiffPage | null>(null);
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setTableId(preview.tables[0]?.table_id);
    setCursor(null);
  }, [preview]);
  useEffect(() => {
    let current = true;
    setPage(null);
    setError(null);
    if (!showDiff || !tableId) return;
    setLoading(true);
    void getDataTaskDiff(preview.plan_id, tableId, cursor)
      .then((value) => {
        if (current) setPage(value);
      })
      .catch((e) => {
        if (current) setError(dataTaskErrorMessage(e));
      })
      .finally(() => {
        if (current) setLoading(false);
      });
    return () => {
      current = false;
    };
  }, [preview.plan_id, tableId, cursor, showDiff]);
  const confirmations = [
    ...preview.risks,
    ...(requiredPreviewConfirmations(preview).includes(TARGET_SCOPE_RISK)
      ? [
          {
            id: TARGET_SCOPE_RISK,
            required: true,
            message: `确认目标范围：${preview.target.database} / ${preview.tables.map((table) => `${table.target_table}，将删除 ${formatDataCount(preview.mode === "replace" ? table.counts.target_rows : table.counts.deleted)} 行`).join("；")}`,
          },
        ]
      : []),
    ...(requiredPreviewConfirmations(preview).includes(EMPTY_SOURCE_RISK)
      ? [
          {
            id: EMPTY_SOURCE_RISK,
            required: true,
            message: "空源将清空对应目标表，我确认此操作",
          },
        ]
      : []),
  ];
  const describeEndpoint = (endpoint: DataEndpoint) =>
    `${connections.find((connection) => connection.id === endpoint.saved_connection_id)?.name ?? endpoint.saved_connection_id} / ${endpoint.database}`;
  const details = [
    ["执行模式", dataTaskModeLabels[preview.mode]],
    ["源端", describeEndpoint(preview.source)],
    ["目标端", describeEndpoint(preview.target)],
    ["源快照采集时间", formatTimestamp(preview.source_captured_at)],
    ["目标快照采集时间", formatTimestamp(preview.target_captured_at)],
    ["预览有效期截止", formatTimestamp(preview.expires_at)],
    ["计划指纹", preview.fingerprint.slice(0, 12)],
  ];
  return (
    <div className="flex flex-col gap-3">
      <dl className="m-0 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
        {details.map(([label, value]) => (
          <Fragment key={label}>
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="m-0 min-w-0 [overflow-wrap:anywhere]">{value}</dd>
          </Fragment>
        ))}
      </dl>
      {preview.tables.map((table) => (
        <TaskSection
          key={table.table_id}
          title={`${table.source_table} → ${preview.target.database}.${table.target_table}`}
        >
          {mappings
            ?.find(
              (mapping) =>
                mapping.source_table === table.source_table &&
                mapping.target_table === table.target_table
            )
            ?.columns.map((column) => (
              <div key={column.target_column}>
                {column.source_column} → {column.target_column}
              </div>
            ))}
          <div className="flex flex-wrap gap-x-3 gap-y-1">
            <span>源行数 {formatDataCount(table.counts.source_rows)}</span>
            <span>目标行数 {formatDataCount(table.counts.target_rows)}</span>
            <span>新增 {formatDataCount(table.counts.inserted)}</span>
            <span>修改 {formatDataCount(table.counts.updated)}</span>
            <span>删除 {formatDataCount(table.counts.deleted)}</span>
            <span>保留 {formatDataCount(table.counts.retained)}</span>
            <span>无变化 {formatDataCount(table.counts.unchanged)}</span>
          </div>
        </TaskSection>
      ))}
      {preview.blockers.map((blocker, i) => (
        <Alert
          key={i}
          variant="destructive"
          title={`${blocker.table ?? ""} ${blocker.message}`}
        />
      ))}
      {confirmations.map((risk) => (
        <Checkbox
          key={risk.id}
          checked={accepted.includes(risk.id)}
          onChange={(event) =>
            onAcceptedChange(
              event.target.checked
                ? [...accepted, risk.id]
                : accepted.filter((id) => id !== risk.id)
            )
          }
        >
          {risk.message}
          {risk.required ? "（必须确认）" : ""}
        </Checkbox>
      ))}
      {showDiff && (
        <>
          <strong className="font-semibold">
            行差异（只读分页，超大值显示截断样本）
          </strong>
          <OptionSelect
            aria-label="差异表"
            className="w-60"
            value={tableId ?? ""}
            options={preview.tables.map((t) => ({
              value: t.table_id,
              label: t.source_table,
            }))}
            onChange={(value) => {
              setTableId(value);
              setCursor(null);
            }}
          />
          <DataTable
            label="行差异"
            className="max-h-96 min-h-32 rounded-md border border-solid border-border"
            loading={loading}
            columns={diffColumns}
            rows={(page?.items ?? []).map((item, index) => ({
              ...item,
              row_id: `${cursor ?? "first"}:${index}`,
            }))}
            rowKey={(row) => row.row_id}
            scrollResetKey={`${tableId}:${cursor ?? ""}`}
          />
          <div className="flex gap-2">
            <Button
              variant="outline"
              size="compact"
              disabled={cursor === null || loading}
              onClick={() => setCursor(null)}
            >
              第一页
            </Button>
            <Button
              variant="outline"
              size="compact"
              disabled={!page?.next_cursor || loading}
              onClick={() => setCursor(page!.next_cursor)}
            >
              下一页
            </Button>
          </div>
        </>
      )}
      {error && <Alert variant="destructive" title={error} />}
      {!!preview.sql_examples.length && (
        <TaskSection title="参数化操作示例（样本）">
          {preview.sql_examples.map((sql, i) => (
            <SqlBlock key={i} sql={sql} />
          ))}
        </TaskSection>
      )}
    </div>
  );
}
export const DataSyncPreview = DataTaskPreviewView;
