import { AlertTriangle, Database, Gauge, RefreshCcw, Search } from "lucide-react";
import { Card } from "@/components/ui/card";
import { buildOperationsDiagnosticActions, buildStatusTrendSummary } from "../../lib/status-diagnostics";
import { cn } from "@/lib/utils";
import type { DiskWatermark, OperationsStatusSnapshot, ServerOperationStatus } from "../../types/status";
import {
  CompactMetric,
  DiagnosticsPanel,
  formatDataBytes,
  formatMillis,
  formatNumber,
  formatPercent,
  RiskFindingsPanel,
} from "./status-overview-tab";

const diskWatermarkLabels: Record<DiskWatermark, string> = {
  normal: "正常",
  low: "Low",
  high: "High",
  flood_stage: "Flood",
  unknown: "未知",
};

const diskWatermarkClasses: Record<DiskWatermark, string> = {
  normal: "border-success-border bg-success-soft text-success",
  low: "border-info-border bg-info-soft text-info",
  high: "border-warning-border bg-warning-soft text-warning",
  flood_stage: "border-destructive-border bg-destructive-soft text-destructive",
  unknown: "border-border bg-surface-subtle text-muted-foreground",
};

function OperationsPanel({ operations }: { operations: ServerOperationStatus }) {
  if (operations.nodeCount === 0) {
    return (
      <Card className="p-4">
        <div className="flex items-start gap-2 text-xs text-muted-foreground">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
          <div>
            <p className="font-bold text-foreground">节点运维指标未返回</p>
            <p className="mt-0.5 text-xs leading-5 text-muted-foreground">基础集群、索引和分片状态仍可用；请检查 `_nodes/stats` 权限。</p>
          </div>
        </div>
      </Card>
    );
  }

  return (
    <div className="grid gap-2 xl:grid-cols-[minmax(0,1.35fr)_minmax(360px,0.65fr)]">
      <Card className="p-3 sm:p-4">
        <div className="flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
          <div>
            <h2 className="text-sm font-semibold text-foreground">核心运维指标</h2>
            <p className="mt-1 text-xs leading-5 text-muted-foreground">
              来自 `_nodes/stats`，吞吐为节点启动以来累计数据。
            </p>
          </div>
          <span className={cn("es-status-badge w-fit rounded-full border px-2 py-0.5 text-[10px] font-bold", diskWatermarkClasses[operations.diskWatermark])}>
            磁盘水位 {diskWatermarkLabels[operations.diskWatermark]}
          </span>
        </div>

        <div className="mt-3 grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
          <CompactMetric
            label="CPU"
            value={`最高 ${formatPercent(operations.maxCpuPercent)}`}
            detail={`平均 ${formatPercent(operations.avgCpuPercent)} · ${formatNumber(operations.nodeCount)} 节点`}
          />
          <CompactMetric
            label="Heap"
            value={`最高 ${formatPercent(operations.maxHeapPercent)}`}
            detail={`${formatDataBytes(operations.heapUsedBytes)} / ${formatDataBytes(operations.heapMaxBytes)}`}
          />
          <CompactMetric
            label="GC"
            value={`${formatNumber(operations.gc.collectionCount)} 次`}
            detail={`累计耗时 ${formatMillis(operations.gc.collectionTimeMs)}`}
          />
          <CompactMetric
            label="Disk"
            value={formatPercent(operations.diskUsedPercent)}
            detail={`可用 ${formatDataBytes(operations.diskAvailableBytes)} · 空闲 ${formatDataBytes(operations.diskFreeBytes)}`}
          />
          <CompactMetric
            label="Thread Pool"
            value={`Queue ${formatNumber(operations.threadPools.queue)}`}
            detail={`Active ${formatNumber(operations.threadPools.active)} · Rejected ${formatNumber(operations.threadPools.rejected)}`}
          />
          <CompactMetric
            label="Breaker"
            value={`${formatDataBytes(operations.breakers.estimatedBytes)}`}
            detail={`Limit ${formatDataBytes(operations.breakers.limitBytes)} · Tripped ${formatNumber(operations.breakers.tripped)}`}
          />
          <CompactMetric
            label="Segments"
            value={formatNumber(operations.segments.count)}
            detail={`内存 ${formatDataBytes(operations.segments.memoryBytes)}`}
          />
          <CompactMetric
            label="Merge"
            value={`Current ${formatNumber(operations.merges.current)}`}
            detail={`累计 ${formatNumber(operations.merges.total)} · ${formatMillis(operations.merges.totalTimeMs)}`}
          />
        </div>

        <div className="mt-3 grid gap-2 lg:grid-cols-3">
          <div className="rounded-md border border-border p-3">
            <div className="flex items-center gap-2">
              <Search className="h-4 w-4 text-info" />
              <p className="text-xs font-bold text-foreground">Search 吞吐</p>
            </div>
            <div className="mt-2 grid grid-cols-2 gap-1.5">
              <CompactMetric label="Query" value={formatNumber(operations.search.queryTotal)} detail={`平均 ${formatMillis(operations.search.queryAvgMs)}`} />
              <CompactMetric label="Fetch" value={formatNumber(operations.search.fetchTotal)} detail={`平均 ${formatMillis(operations.search.fetchAvgMs)}`} />
            </div>
          </div>
          <div className="rounded-md border border-border p-3">
            <div className="flex items-center gap-2">
              <Database className="h-4 w-4 text-success" />
              <p className="text-xs font-bold text-foreground">Indexing 吞吐</p>
            </div>
            <div className="mt-2 grid grid-cols-2 gap-1.5">
              <CompactMetric label="Index" value={formatNumber(operations.indexing.indexTotal)} detail={`平均 ${formatMillis(operations.indexing.indexAvgMs)}`} />
              <CompactMetric label="Delete" value={formatNumber(operations.indexing.deleteTotal)} detail={`平均 ${formatMillis(operations.indexing.deleteAvgMs)}`} />
            </div>
          </div>
          <div className="rounded-md border border-border p-3">
            <div className="flex items-center gap-2">
              <RefreshCcw className="h-4 w-4 text-warning" />
              <p className="text-xs font-bold text-foreground">Refresh</p>
            </div>
            <div className="mt-2 grid grid-cols-2 gap-1.5">
              <CompactMetric label="Total" value={formatNumber(operations.refresh.total)} detail={`平均 ${formatMillis(operations.refresh.avgMs)}`} />
              <CompactMetric label="Time" value={formatMillis(operations.refresh.totalTimeMs)} detail="累计刷新耗时" />
            </div>
          </div>
        </div>
      </Card>

      <Card className="p-3 sm:p-4">
        <div className="flex items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">节点压力</h2>
          </div>
          <Gauge className="h-4 w-4 text-muted-foreground" />
        </div>
        <div className="mt-3 space-y-2">
          {operations.nodes.slice(0, 6).map((node) => (
            <div key={node.id} className="rounded-md border border-border p-3">
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <p className="truncate text-xs font-semibold text-foreground">{node.name}</p>
                  <p className="mt-0.5 text-[11px] text-muted-foreground">{node.id}</p>
                </div>
                <span className={cn("es-status-badge shrink-0 rounded-full border px-1.5 py-px text-[10px] font-bold", diskWatermarkClasses[node.diskWatermark])}>
                  {diskWatermarkLabels[node.diskWatermark]}
                </span>
              </div>
              <div className="mt-2 grid grid-cols-3 gap-1.5 text-[11px]">
                <p className="rounded-sm bg-background px-2 py-1">
                  CPU <span className="font-bold text-foreground">{formatPercent(node.cpuPercent)}</span>
                </p>
                <p className="rounded-sm bg-background px-2 py-1">
                  Heap <span className="font-bold text-foreground">{formatPercent(node.heapPercent)}</span>
                </p>
                <p className="rounded-sm bg-background px-2 py-1">
                  Disk <span className="font-bold text-foreground">{formatPercent(node.diskUsedPercent)}</span>
                </p>
              </div>
            </div>
          ))}
        </div>
        {operations.topThreadPools.length ? (
          <div className="mt-3 border-t border-border pt-3">
            <p className="text-xs font-bold text-foreground">Thread Pool 热点</p>
            <div className="mt-2 space-y-1.5">
              {operations.topThreadPools.slice(0, 4).map((pool) => (
                <p key={pool.name} className="flex items-center gap-2 rounded-sm bg-background px-2 py-1 text-[11px] text-muted-foreground">
                  <span className="min-w-0 flex-1 truncate font-bold text-foreground">{pool.name}</span>
                  <span>Q {formatNumber(pool.queue)}</span>
                  <span>R {formatNumber(pool.rejected)}</span>
                </p>
              ))}
            </div>
          </div>
        ) : null}
      </Card>
    </div>
  );
}

function TrendPanel({ history }: { history: OperationsStatusSnapshot[] }) {
  const trend = buildStatusTrendSummary(history);
  if (!trend) {
    return null;
  }

  return (
    <Card className="p-3 sm:p-4">
      <div>
        <h2 className="text-sm font-semibold text-foreground">最近快照增量</h2>
        <p className="mt-1 text-xs leading-5 text-muted-foreground">
          基于最近两次手动/页面刷新计算，间隔 {formatNumber(trend.intervalSeconds)} 秒。
        </p>
      </div>
      <div className="mt-3 grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
        <CompactMetric label="Search QPS" value={String(trend.searchQueriesPerSecond)} detail={`增量 ${formatNumber(trend.searchQueriesDelta)}`} />
        <CompactMetric label="Indexing/s" value={String(trend.indexingPerSecond)} detail={`增量 ${formatNumber(trend.indexingDelta)}`} />
        <CompactMetric label="Rejected" value={formatNumber(trend.threadPoolRejectedDelta)} detail="Thread pool rejected 增量" />
        <CompactMetric label="Breaker" value={formatNumber(trend.breakerTrippedDelta)} detail="Circuit breaker tripped 增量" />
      </div>
    </Card>
  );
}

export function StatusOperationsTab({
  snapshot,
  history,
}: {
  snapshot: OperationsStatusSnapshot;
  history: OperationsStatusSnapshot[];
}) {
  const actions = buildOperationsDiagnosticActions(snapshot);

  return (
    <div className="space-y-3">
      {snapshot.partialFailures.length ? (
        <div className="flex items-start gap-2 rounded-lg border border-warning-border bg-warning-soft p-2.5 text-xs leading-5 text-warning sm:text-sm">
          <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
          <div>
            <p className="font-bold">状态指标不完整</p>
            <p className="mt-0.5">{snapshot.partialFailures[0]}</p>
          </div>
        </div>
      ) : null}

      <RiskFindingsPanel risks={snapshot.risks} />

      <DiagnosticsPanel actions={actions} />

      <TrendPanel history={history} />

      <OperationsPanel operations={snapshot.operations} />
    </div>
  );
}
