import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useEffect, useMemo, useRef, useState } from "react";

import { useConfirmDialog } from "../../components/useConfirmDialog";
import { useTransientFeedback } from "../../components/useTransientFeedback";

import {
  acknowledgeStreamPendingEntries,
  claimStreamPendingEntries,
  createStreamConsumerGroup,
  deleteStreamConsumer,
  deleteStreamConsumerGroup,
  getStreamConsumerGroups,
  getStreamConsumers,
  getStreamPendingEntries,
} from "../../lib/tauri";
import type {
  StreamConsumer,
  StreamConsumerGroup,
  StreamPendingEntry,
} from "../../lib/types";
import { browserErrorMessage } from "./browserState";
import StreamAdvancedPanel from "./StreamAdvancedPanel";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { cn } from "@/lib/utils";
import { actionTableClass, cardClass, emptyTextClass, noteClass, panelHeadingClass, sectionHeadingClass, tableClass } from "../../components/classNames";

interface StreamConsumerGroupsProps {
  connectionId: string;
  streamKey: string;
  onBusyChange?: (busy: boolean) => void;
}

function formatIdle(idleMs: number): string {
  return `${idleMs} ms`;
}

export function StreamConsumerGroups({
  connectionId,
  streamKey,
  onBusyChange,
}: StreamConsumerGroupsProps) {
  const [groups, setGroups] = useState<StreamConsumerGroup[]>([]);
  const [selectedGroupName, setSelectedGroupName] = useState("");
  const [consumers, setConsumers] = useState<StreamConsumer[]>([]);
  const [pending, setPending] = useState<StreamPendingEntry[]>([]);
  const [selectedPendingIds, setSelectedPendingIds] = useState<string[]>([]);
  const [claimConsumer, setClaimConsumer] = useState("");
  const [claimIdle, setClaimIdle] = useState("0");
  const [claimNotice, setClaimNotice, claimNoticeToken] = useTransientFeedback<{
    kind: "success" | "error";
    message: string;
  }>();
  const scopeRef = useRef("");
  scopeRef.current = JSON.stringify([connectionId, streamKey, selectedGroupName]);
  const mutationRef = useRef(0);
  const [groupName, setGroupName] = useState("");
  const [lastDeliveredId, setLastDeliveredId] = useState("$");
  const [loading, setLoading] = useState(false);
  const [detailsLoading, setDetailsLoading] = useState(false);
  const [localBusy, setBusy] = useState(false);
  const [advancedBusy, setAdvancedBusy] = useState(false);
  const busy = localBusy || advancedBusy;
  const busyCallback = useRef(onBusyChange);
  busyCallback.current = onBusyChange;
  useEffect(() => { busyCallback.current?.(busy); }, [busy]);
  useEffect(() => () => { busyCallback.current?.(false); }, []);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [detailsRefresh, setDetailsRefresh] = useState(0);
  const confirmationScope = JSON.stringify([
    connectionId, streamKey, selectedGroupName, consumers, selectedPendingIds,
    claimConsumer, claimIdle, busy, loading, detailsLoading, detailsRefresh,
  ]);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 作用域变化时生成新的确认令牌
  const confirmationToken = useMemo(() => ({}), [confirmationScope]);
  const confirmationTokenRef = useRef(confirmationToken);
  confirmationTokenRef.current = confirmationToken;
  const { confirm, confirmationDialog } = useConfirmDialog(confirmationScope);
  const inFlightRef = useRef(false);
  const mountedRef = useRef(false);
  const groupsRequestRef = useRef(0);
  const detailsRequestRef = useRef(0);
  const connectionRef = useRef(connectionId);
  const streamKeyRef = useRef(streamKey);
  connectionRef.current = connectionId;
  streamKeyRef.current = streamKey;

  useEffect(() => {
    mutationRef.current += 1;
    inFlightRef.current = false;
    setBusy(false);
    setAdvancedBusy(false);
    setClaimNotice(null);
  }, [connectionId, streamKey, selectedGroupName, setClaimNotice]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      groupsRequestRef.current += 1;
      detailsRequestRef.current += 1;
    };
  }, []);

  const isGroupCurrent = (token: number) =>
    mountedRef.current &&
    groupsRequestRef.current === token &&
    connectionRef.current === connectionId &&
    streamKeyRef.current === streamKey;

  const isDetailsCurrent = (token: number) =>
    mountedRef.current &&
    detailsRequestRef.current === token &&
    connectionRef.current === connectionId &&
    streamKeyRef.current === streamKey;

  const loadGroups = async () => {
    const token = groupsRequestRef.current + 1;
    groupsRequestRef.current = token;
    setLoading(true);
    setError(null);
    try {
      const nextGroups = await getStreamConsumerGroups({
        connection_id: connectionId,
        key: streamKey,
      });
      if (!isGroupCurrent(token)) {
        return;
      }
      setGroups(nextGroups);
      setSelectedGroupName((current) =>
        nextGroups.some((group) => group.name === current)
          ? current
          : nextGroups[0]?.name ?? "",
      );
    } catch (caught) {
      if (isGroupCurrent(token)) {
        setError(browserErrorMessage(caught, "加载 Consumer Groups 失败，请稍后重试。"));
        setGroups([]);
        setSelectedGroupName("");
      }
    } finally {
      if (isGroupCurrent(token)) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    groupsRequestRef.current += 1;
    detailsRequestRef.current += 1;
    setBusy(false);
    setClaimConsumer("");
    setClaimIdle("0");
    setGroups([]);
    setSelectedGroupName("");
    setConsumers([]);
    setPending([]);
    setSelectedPendingIds([]);
    setError(null);
    void loadGroups();
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 只在切换连接或 Stream 时重新加载
  }, [connectionId, streamKey]);

  useEffect(() => {
    const token = detailsRequestRef.current + 1;
    detailsRequestRef.current = token;
    setSelectedPendingIds([]);
    if (!selectedGroupName) {
      setConsumers([]);
      setPending([]);
      setDetailsLoading(false);
      return;
    }

    setDetailsLoading(true);
    setError(null);
    const groupInput = {
      connection_id: connectionId,
      key: streamKey,
      group: selectedGroupName,
    };
    Promise.all([
      getStreamConsumers(groupInput),
      getStreamPendingEntries({ ...groupInput, count: 100, consumer: null }),
    ])
      .then(([nextConsumers, nextPending]) => {
        if (!isDetailsCurrent(token)) {
          return;
        }
        setConsumers(nextConsumers);
        setPending(nextPending);
      })
      .catch((caught) => {
        if (isDetailsCurrent(token)) {
          setError(browserErrorMessage(caught, "加载 Consumer Group 详情失败，请稍后重试。"));
          setConsumers([]);
          setPending([]);
        }
      })
      .finally(() => {
        if (isDetailsCurrent(token)) {
          setDetailsLoading(false);
        }
      });
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 只在选中分组或手动刷新时重新加载详情
  }, [connectionId, streamKey, selectedGroupName, detailsRefresh]);

  const selectedGroup = groups.find((group) => group.name === selectedGroupName) ?? null;

  const refresh = async () => {
    setClaimNotice(null);
    await loadGroups();
    if (mountedRef.current) {
      setDetailsRefresh((current) => current + 1);
    }
  };

  const handleCreateGroup = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const trimmedName = groupName.trim();
    const trimmedId = lastDeliveredId.trim();
    if (trimmedName === "") {
      setError("Consumer Group 名称不能为空。");
      return;
    }
    if (trimmedId === "") {
      setError("起始 ID 不能为空。");
      return;
    }

    setBusy(true);
    setError(null);
    try {
      await createStreamConsumerGroup({
        connection_id: connectionId,
        key: streamKey,
        name: trimmedName,
        last_delivered_id: trimmedId,
      });
      setGroupName("");
      await refresh();
    } catch (caught) {
      setError(browserErrorMessage(caught, "创建 Consumer Group 失败，请稍后重试。"));
    } finally {
      setBusy(false);
    }
  };

  const handleDeleteGroup = async () => {
    if (!selectedGroup || busy || loading || detailsLoading || inFlightRef.current) return;
    const input = { connection_id: connectionId, key: streamKey, name: selectedGroup.name };
    const scope = scopeRef.current;
    const generation = mutationRef.current;
    if (!await confirm(`确定删除 Consumer Group “${input.name}”吗？`)) return;
    if (!mountedRef.current || confirmationTokenRef.current !== confirmationToken
        || scopeRef.current !== scope || mutationRef.current !== generation || inFlightRef.current) return;
    const token = ++mutationRef.current;
    const isCurrent = () => mountedRef.current && scopeRef.current === scope && mutationRef.current === token;
    inFlightRef.current = true;
    setBusy(true);
    setError(null);
    try {
      await deleteStreamConsumerGroup(input);
      if (isCurrent()) await refresh();
    } catch (caught) {
      if (isCurrent()) setError(browserErrorMessage(caught, "删除 Consumer Group 失败，请稍后重试。"));
    } finally {
      if (isCurrent()) { inFlightRef.current = false; setBusy(false); }
    }
  };

  const handleDeleteConsumer = async (consumer: StreamConsumer) => {
    if (!selectedGroup || busy || loading || detailsLoading || inFlightRef.current) return;
    const input = { connection_id: connectionId, key: streamKey, group: selectedGroup.name, consumer: consumer.name };
    const scope = scopeRef.current;
    const generation = mutationRef.current;
    if (!await confirm(`确定删除消费者“${input.consumer}”吗？这会移除其 Pending 记录。`)) return;
    if (!mountedRef.current || confirmationTokenRef.current !== confirmationToken
        || scopeRef.current !== scope || mutationRef.current !== generation || inFlightRef.current) return;
    const token = ++mutationRef.current;
    const isCurrent = () => mountedRef.current && scopeRef.current === scope && mutationRef.current === token;
    inFlightRef.current = true;
    setBusy(true);
    setError(null);
    try {
      await deleteStreamConsumer(input);
      if (isCurrent()) await refresh();
    } catch (caught) {
      if (isCurrent()) setError(browserErrorMessage(caught, "删除消费者失败，请稍后重试。"));
    } finally {
      if (isCurrent()) { inFlightRef.current = false; setBusy(false); }
    }
  };

  const handleAcknowledge = async () => {
    if (!selectedGroup || selectedPendingIds.length === 0) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await acknowledgeStreamPendingEntries({
        connection_id: connectionId,
        key: streamKey,
        group: selectedGroup.name,
        entries: selectedPendingIds,
      });
      setSelectedPendingIds([]);
      await refresh();
    } catch (caught) {
      setError(browserErrorMessage(caught, "确认 Pending 消息失败，请稍后重试。"));
    } finally {
      setBusy(false);
    }
  };

  const handleClaim = async () => {
    const minIdleMs = Number(claimIdle);
    if (!selectedGroup || selectedPendingIds.length === 0 || busy || loading || detailsLoading || inFlightRef.current) return;
    if (!claimConsumer.trim() || claimConsumer.length > 256 || !/^\d+$/.test(claimIdle)
        || !Number.isSafeInteger(minIdleMs) || minIdleMs < 0) {
      setError("请填写目标消费者和有效的非负整数空闲时间。");
      return;
    }
    const entries = [...selectedPendingIds];
    const input = {
      connection_id: connectionId, key: streamKey, group: selectedGroup.name,
      consumer: claimConsumer, min_idle_ms: minIdleMs, entries,
    };
    const scope = scopeRef.current;
    const generation = mutationRef.current;
    if (!await confirm(
      `将 ${entries.length} 条 Pending 消息转移给“${input.consumer}”？这会改变消息所属消费者。`,
      { title: "确认转移 Pending", confirmLabel: "确认转移", danger: false },
    )) return;
    if (!mountedRef.current || confirmationTokenRef.current !== confirmationToken
        || scopeRef.current !== scope || mutationRef.current !== generation || inFlightRef.current) return;
    const token = ++mutationRef.current;
    const isCurrent = () => mountedRef.current && scopeRef.current === scope && mutationRef.current === token;
    inFlightRef.current = true;
    setBusy(true); setError(null); setClaimNotice(null);
    try {
      const claimed = await claimStreamPendingEntries(input);
      if (!isCurrent()) return;
      setSelectedPendingIds([]);
      await refresh();
      if (isCurrent()) {
        setClaimNotice({
          kind: claimed.length === entries.length ? "success" : "error",
          message: `已转移 ${claimed.length} / ${entries.length} 条；不满足空闲条件或已不在 Pending 的消息不会转移。`,
        });
      }
    } catch (caught) {
      if (isCurrent()) setError(browserErrorMessage(caught, "转移 Pending 消息失败，请稍后重试。"));
    } finally {
      if (isCurrent()) { inFlightRef.current = false; setBusy(false); }
    }
  };

  const togglePending = (id: string) => {
    setSelectedPendingIds((current) =>
      current.includes(id) ? current.filter((entryId) => entryId !== id) : [...current, id],
    );
  };

  const allPendingSelected =
    pending.length > 0 && pending.every((entry) => selectedPendingIds.includes(entry.id));

  return (
    <section className="grid min-w-0 gap-4" aria-labelledby="stream-consumer-groups-title">
      {confirmationDialog}
      <div className={cn(panelHeadingClass, "items-center flex-wrap")}>
        <div>
          <h3 id="stream-consumer-groups-title">Consumer Groups</h3>
          <p className={noteClass}>管理消费组、消费者与待确认消息。</p>
        </div>
        <Button
          variant="ghost"
          size="compact"
          onClick={() => void refresh()}
          disabled={busy || loading}
        >
          刷新 Groups
        </Button>
      </div>

      <form className={cn(cardClass, "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3 p-4")} onSubmit={(event) => void handleCreateGroup(event)}>
        <FormField label="Consumer Group 名称">
          {(control) => (
            <Input
              {...control}
              size="compact"
              aria-label="Consumer Group 名称"
              value={groupName}
              onChange={(event) => setGroupName(event.target.value)}
              disabled={busy}
              maxLength={256}
            />
          )}
        </FormField>
        <FormField label="起始 ID">
          {(control) => (
            <Input
              {...control}
              size="compact"
              aria-label="起始 ID"
              value={lastDeliveredId}
              onChange={(event) => setLastDeliveredId(event.target.value)}
              disabled={busy}
              maxLength={256}
            />
          )}
        </FormField>
        <Button size="compact" type="submit" disabled={busy}>
          创建 Group
        </Button>
      </form>

      {error ? <Toast kind="error" message={error} onClose={() => setError(null)} resetKey={errorToken} /> : null}

      <div className="flex flex-wrap items-end gap-2.5 [&>div]:min-w-0 [&>div]:flex-1">
        <FormField label="选择 Consumer Group">
          {(control) => (
            <OptionSelect
              {...control}
              aria-label="选择 Consumer Group"
              value={selectedGroupName}
              disabled={busy || groups.length === 0}
              placeholder={loading ? "正在加载…" : "请选择 Consumer Group"}
              clearLabel={loading ? "正在加载…" : "请选择 Consumer Group"}
              onChange={setSelectedGroupName}
              options={groups.map((group) => ({ value: group.name, label: group.name }))}
            />
          )}
        </FormField>
        <Button
          variant="destructive-outline"
          size="compact"
          onClick={() => void handleDeleteGroup()}
          disabled={busy || loading || detailsLoading || selectedGroup === null}
        >
          删除 Group
        </Button>
      </div>

      {selectedGroup ? (
        <div className="grid grid-cols-[minmax(0,0.65fr)_minmax(0,0.65fr)_minmax(0,1fr)] rounded-md border border-border [&>div+div]:border-l [&>div]:grid [&>div]:min-w-0 [&>div]:gap-2 [&>div]:border-border [&>div]:px-4 [&>div]:py-3.5 [&_:is(strong,code)]:font-mono [&_:is(strong,code)]:text-[13px] [&_:is(strong,code)]:font-medium [&_:is(strong,code)]:[overflow-wrap:anywhere] [&_span]:text-xs [&_span]:text-muted-foreground" aria-label="Consumer Group 摘要">
          <div>
            <span>Pending</span>
            <strong>{selectedGroup.pending}</strong>
          </div>
          <div>
            <span>消费者</span>
            <strong>{selectedGroup.consumers}</strong>
          </div>
          <div>
            <span>最后投递 ID</span>
            <code>{selectedGroup.last_delivered_id}</code>
          </div>
        </div>
      ) : null}

      <div className="grid grid-cols-[minmax(0,1fr)] items-start gap-4" aria-busy={detailsLoading}>
        <section className={cn(cardClass, "content-start gap-4 p-4")} aria-labelledby="stream-consumers-title">
          <div className={sectionHeadingClass}>
            <h4 id="stream-consumers-title">消费者</h4>
            <span>{consumers.length}</span>
          </div>
          {consumers.length === 0 ? (
            <p className={cn(emptyTextClass, "px-3 py-6 text-center")}>
              {detailsLoading ? "正在加载消费者…" : "当前 Group 没有消费者。"}
            </p>
          ) : (
            <div className="min-w-0 max-w-full overflow-x-auto">
              <table className={actionTableClass}>
                <thead>
                  <tr>
                    <th>名称</th>
                    <th>Pending</th>
                    <th>空闲</th>
                    <th aria-label="操作" />
                  </tr>
                </thead>
                <tbody>
                  {consumers.map((consumer) => (
                    <tr key={consumer.name}>
                      <td><code>{consumer.name}</code></td>
                      <td>{consumer.pending}</td>
                      <td>{formatIdle(consumer.idle_ms)}</td>
                      <td>
                        <Button
                          variant="ghost"
                          size="compact"
                          onClick={() => void handleDeleteConsumer(consumer)}
                          disabled={busy || loading || detailsLoading}
                          aria-label={`删除消费者 ${consumer.name}`}
                        >
                          删除
                        </Button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>

        <section className={cn(cardClass, "content-start gap-4 p-4")} aria-labelledby="stream-pending-title">
          <div className={sectionHeadingClass}>
            <div>
              <h4 id="stream-pending-title">Pending 消息</h4>
              <span className={noteClass}>最多显示 100 条</span>
            </div>
            <div className="flex flex-wrap items-center justify-end gap-2.5">
              <Button
                variant="ghost"
                size="compact"
                onClick={() =>
                  setSelectedPendingIds(allPendingSelected ? [] : pending.map((entry) => entry.id))
                }
                disabled={busy || pending.length === 0}
              >
                {allPendingSelected ? "取消全选" : "选择当前 Pending"}
              </Button>
              <Button
                variant="outline"
                size="compact"
                onClick={() => void handleAcknowledge()}
                disabled={busy || selectedPendingIds.length === 0}
              >
                确认选中
              </Button>
            </div>
          </div>
          <div className={cn(cardClass, "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3 p-4")}>
            <FormField label="目标消费者">
              {(control) => (
                <Input
                {...control}
                size="compact"
                aria-label="目标消费者"
                value={claimConsumer}
                maxLength={256}
                onChange={(event) => setClaimConsumer(event.target.value)}
                disabled={busy}
              />
              )}
            </FormField>
            <FormField label="最小空闲时间（毫秒）">
              {(control) => (
                <Input
                {...control}
                size="compact"
                aria-label="最小空闲时间（毫秒）"
                type="number"
                min="0"
                step="1"
                value={claimIdle}
                onChange={(event) => setClaimIdle(event.target.value)}
                disabled={busy}
              />
              )}
            </FormField>
            <Button
            variant="outline"
            size="compact"
            onClick={() => void handleClaim()}
            disabled={busy || loading || detailsLoading || !selectedGroup || !claimConsumer.trim() || selectedPendingIds.length === 0}
          >
              转移选中 Pending
            </Button>
          </div>
          {claimNotice ? <Toast
            kind={claimNotice.kind}
            message={claimNotice.message}
            onClose={() => setClaimNotice(null)}
            resetKey={claimNoticeToken}
          /> : null}
          {pending.length === 0 ? (
            <p className={cn(emptyTextClass, "px-3 py-6 text-center")}>
              {detailsLoading ? "正在加载 Pending…" : "当前 Group 没有 Pending 消息。"}
            </p>
          ) : (
            <div className="min-w-0 max-w-full overflow-x-auto">
              <table className={tableClass}>
                <thead>
                  <tr>
                    <th aria-label="选择" />
                    <th>ID</th>
                    <th>消费者</th>
                    <th>空闲</th>
                    <th>投递次数</th>
                  </tr>
                </thead>
                <tbody>
                  {pending.map((entry) => (
                    <tr key={entry.id}>
                      <td>
                        <Checkbox
                          aria-label={`选择 Pending ${entry.id}`}
                          checked={selectedPendingIds.includes(entry.id)}
                          onChange={() => togglePending(entry.id)}
                          disabled={busy}
                        />
                      </td>
                      <td><code>{entry.id}</code></td>
                      <td><code>{entry.consumer}</code></td>
                      <td>{formatIdle(entry.idle_ms)}</td>
                      <td>{entry.deliveries}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>

      {selectedGroup && <StreamAdvancedPanel
        key={JSON.stringify([connectionId, streamKey, selectedGroup.name])}
        connectionId={connectionId}
        streamKey={streamKey}
        group={selectedGroup.name}
        lastDeliveredId={selectedGroup.last_delivered_id}
        disabled={busy || loading || detailsLoading}
        onChanged={refresh}
        onBusyChange={setAdvancedBusy}
      />}

    </section>
  );
}

export default StreamConsumerGroups;
