import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { Activity, Download, Info, MessagesSquare, Pause, Play, Search, Send, Square, Trash2, type LucideIcon } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useTransientFeedback } from "../../components/useTransientFeedback";

import {
  clearSlowLogs,
  getSlowLogConfig,
  getSlowLogs,
  publishPubSub,
  startProfiler,
  startPubSub,
  stopProfiler,
  stopPubSub,
  updateSlowLogConfig,
} from "../../lib/tauri";
import type {
  ProfilerEvent,
  ProfilerSession,
  ProfilerStatusEvent,
  PubSubMessageEvent,
  PubSubSession,
  PubSubStatusEvent,
  SlowLogConfig,
  SlowLogEntry,
} from "../../lib/types";
import {
  appendProfilerEvent,
  appendPubSubMessage,
  formatProfilerCommand,
  formatProfilerTime,
  formatPubSubTime,
  formatSlowLogDuration,
  formatSlowLogTime,
  parsePubSubTopics,
  toUserFacingObservabilityError,
} from "./observabilityState";
import { buildProfilerExport, buildPubSubExport, buildSlowLogExport, downloadObservabilityExport, filterProfilerEvents, filterPubSubMessages, filterSlowLogs, type ObservabilityExport } from "./observabilityExport";
import { usePausedFeed } from "./usePausedFeed";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { dangerNoticeClass, emptyStateClass, emptyTextClass, eyebrowClass, helpClass, metaClass, panelClass, panelHeadingClass, statusNoticeClass, tableClass, tableWrapClass, tagClass } from "../../components/classNames";

const PUBSUB_MESSAGE_EVENT = "redix://pubsub/message";
const PUBSUB_STATUS_EVENT = "redix://pubsub/status";
const PROFILER_EVENT = "redix://profiler/event";
const PROFILER_STATUS_EVENT = "redix://profiler/status";

type ObservabilityTab = "slowlog" | "pubsub" | "profiler";

const observabilityTabs: { value: ObservabilityTab; label: string; description: string }[] = [
  { value: "slowlog", label: "Slow Log", description: "慢命令记录" },
  { value: "pubsub", label: "Pub/Sub", description: "频道消息流" },
  { value: "profiler", label: "Profiler", description: "实时命令监控" },
];

const sectionTitleClass =
  "min-w-0 [&>h3]:m-0 [&>h3]:text-sm [&>h3]:font-semibold [&>p]:mb-0 [&>p]:mt-1 [&>p]:text-xs [&>p]:leading-normal [&>p]:text-muted-foreground";

interface ObservabilityPageProps {
  connectionId: string;
  isCluster?: boolean;
}

export function ObservabilityPage({ connectionId, isCluster }: ObservabilityPageProps) {
  return <ObservabilitySessionPage key={`${connectionId}:${isCluster}`} connectionId={connectionId} isCluster={isCluster} />;
}

function ObservabilitySessionPage({ connectionId, isCluster = false }: ObservabilityPageProps) {
  const [tab, setTab] = useState<ObservabilityTab>("slowlog");
  const [slowLogs, setSlowLogs] = useState<SlowLogEntry[]>([]);
  const [slowLogConfig, setSlowLogConfig] = useState<SlowLogConfig | null>(null);
  const [slowLogCount, setSlowLogCount] = useState("50");
  const [slowLogMaxLen, setSlowLogMaxLen] = useState("");
  const [slowLogSlowerThan, setSlowLogSlowerThan] = useState("");
  const [slowLogLoading, setSlowLogLoading] = useState(true);
  const [slowLogBusy, setSlowLogBusy] = useState(false);
  const [topicText, setTopicText] = useState("events");
  const [topicPattern, setTopicPattern] = useState(false);
  const [pubSubSession, setPubSubSession] = useState<PubSubSession | null>(null);
  const [pubSubStatus, setPubSubStatus] = useState("idle");
  const [pubSubMessages, setPubSubMessages] = useState<PubSubMessageEvent[]>([]);
  const [pubSubBusy, setPubSubBusy] = useState(false);
  const [publishChannel, setPublishChannel] = useState("events");
  const [publishMessage, setPublishMessage] = useState("");
  const [publishFeedback, setPublishFeedback, publishFeedbackToken] = useTransientFeedback();
  const [profilerSession, setProfilerSession] = useState<ProfilerSession | null>(null);
  const [profilerStatus, setProfilerStatus] = useState("idle");
  const [profilerEvents, setProfilerEvents] = useState<ProfilerEvent[]>([]);
  const [profilerBusy, setProfilerBusy] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const sessionRef = useRef<PubSubSession | null>(null);
  const profilerSessionRef = useRef<ProfilerSession | null>(null);
  const requestRef = useRef(0);
  const activeRef = useRef(true);

  useEffect(() => {
    activeRef.current = true;
    return () => { activeRef.current = false; };
  }, []);

  useEffect(() => {
    if (isCluster) {
      requestRef.current += 1;
      setSlowLogConfig(null);
      setSlowLogs([]);
      setSlowLogLoading(false);
      setError(null);
      return;
    }

    let disposed = false;
    const requestId = requestRef.current + 1;
    requestRef.current = requestId;
    setSlowLogLoading(true);
    setError(null);

    void Promise.all([
      getSlowLogConfig(connectionId),
      getSlowLogs({
        connection_id: connectionId,
        count: Number(slowLogCount),
      }),
    ])
      .then(([config, logs]) => {
        if (disposed || requestRef.current !== requestId) {
          return;
        }
        setSlowLogConfig(config);
        setSlowLogMaxLen(String(config.slowlog_max_len));
        setSlowLogSlowerThan(String(config.slowlog_log_slower_than));
        setSlowLogs(logs);
      })
      .catch((reason: unknown) => {
        if (!disposed && requestRef.current === requestId) {
          setError(toUserFacingObservabilityError(reason));
        }
      })
      .finally(() => {
        if (!disposed && requestRef.current === requestId) {
          setSlowLogLoading(false);
        }
      });

    return () => {
      disposed = true;
      requestRef.current += 1;
    };
  }, [connectionId, isCluster, slowLogCount, setError]);

  useEffect(() => {
    let disposed = false;
    let unlistenMessage: (() => void) | undefined;
    let unlistenStatus: (() => void) | undefined;
    let unlistenProfiler: (() => void) | undefined;
    let unlistenProfilerStatus: (() => void) | undefined;

    void Promise.all([
      listen<PubSubMessageEvent>(PUBSUB_MESSAGE_EVENT, (event) => {
        const payload = event.payload;
        const session = sessionRef.current;
        if (
          payload.connection_id !== connectionId ||
          session === null ||
          payload.session_id !== session.session_id
        ) {
          return;
        }
        setPubSubMessages((current) => appendPubSubMessage(current, payload));
      }),
      listen<PubSubStatusEvent>(PUBSUB_STATUS_EVENT, (event) => {
        const payload = event.payload;
        const session = sessionRef.current;
        if (
          payload.connection_id !== connectionId ||
          (session !== null && payload.session_id !== session.session_id)
        ) {
          return;
        }
        setPubSubStatus(payload.state);
      }),
      listen<ProfilerEvent>(PROFILER_EVENT, (event) => {
        const payload = event.payload;
        const session = profilerSessionRef.current;
        if (
          payload.connection_id !== connectionId ||
          session === null ||
          payload.session_id !== session.session_id
        ) {
          return;
        }
        setProfilerEvents((current) => appendProfilerEvent(current, payload));
      }),
      listen<ProfilerStatusEvent>(PROFILER_STATUS_EVENT, (event) => {
        const payload = event.payload;
        const session = profilerSessionRef.current;
        if (
          payload.connection_id !== connectionId ||
          (session !== null && payload.session_id !== session.session_id)
        ) {
          return;
        }
        setProfilerStatus(payload.state);
      }),
    ])
      .then(([messageUnlisten, statusUnlisten, profilerUnlisten, profilerStatusUnlisten]) => {
        if (disposed) {
          messageUnlisten();
          statusUnlisten();
          profilerUnlisten();
          profilerStatusUnlisten();
          return;
        }
        unlistenMessage = messageUnlisten;
        unlistenStatus = statusUnlisten;
        unlistenProfiler = profilerUnlisten;
        unlistenProfilerStatus = profilerStatusUnlisten;
      })
      .catch((reason: unknown) => {
        if (!disposed) {
          setError(toUserFacingObservabilityError(reason));
        }
      });

    return () => {
      disposed = true;
      unlistenMessage?.();
      unlistenStatus?.();
      unlistenProfiler?.();
      unlistenProfilerStatus?.();
      const session = sessionRef.current;
      sessionRef.current = null;
      if (session) {
        void stopPubSub({
          connection_id: session.connection_id,
          session_id: session.session_id,
        }).catch(() => undefined);
      }
      const profiler = profilerSessionRef.current;
      profilerSessionRef.current = null;
      if (profiler) {
        void stopProfiler({
          connection_id: profiler.connection_id,
          session_id: profiler.session_id,
        }).catch(() => undefined);
      }
    };
  }, [connectionId, setError]);

  const refreshSlowLogs = async () => {
    setSlowLogBusy(true);
    setError(null);
    try {
      const logs = await getSlowLogs({
        connection_id: connectionId,
        count: Number(slowLogCount),
      });
      setSlowLogs(logs);
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setSlowLogBusy(false);
    }
  };

  const handleClearSlowLogs = async () => {
    setSlowLogBusy(true);
    setError(null);
    try {
      await clearSlowLogs(connectionId);
      setSlowLogs([]);
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setSlowLogBusy(false);
    }
  };

  const handleSaveSlowLogConfig = async () => {
    const maxLen = Number.parseInt(slowLogMaxLen, 10);
    const slowerThan = Number.parseInt(slowLogSlowerThan, 10);
    if (!Number.isSafeInteger(maxLen) || maxLen < 0 || !Number.isSafeInteger(slowerThan)) {
      setError("Slow Log 配置必须是有效的整数。");
      return;
    }

    setSlowLogBusy(true);
    setError(null);
    try {
      const config = await updateSlowLogConfig({
        connection_id: connectionId,
        slowlog_max_len: maxLen,
        slowlog_log_slower_than: slowerThan,
      });
      setSlowLogConfig(config);
      setSlowLogMaxLen(String(config.slowlog_max_len));
      setSlowLogSlowerThan(String(config.slowlog_log_slower_than));
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setSlowLogBusy(false);
    }
  };

  const handleStartPubSub = async () => {
    const topics = parsePubSubTopics(topicText, topicPattern);
    if (topics.length === 0) {
      setError("至少输入一个频道或模式。");
      return;
    }

    setPubSubBusy(true);
    setError(null);
    setPublishFeedback(null);
    const sessionId = createSessionId();
    try {
      const session = await startPubSub({
        connection_id: connectionId,
        session_id: sessionId,
        topics,
      });
      if (!activeRef.current) {
        await stopPubSub({ connection_id: session.connection_id, session_id: session.session_id });
        return;
      }
      sessionRef.current = session;
      setPubSubSession(session);
      setPubSubStatus("running");
      setPubSubMessages([]);
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setPubSubBusy(false);
    }
  };

  const handleStopPubSub = async () => {
    const session = sessionRef.current;
    if (!session) {
      return;
    }

    setPubSubBusy(true);
    setError(null);
    try {
      await stopPubSub({
        connection_id: session.connection_id,
        session_id: session.session_id,
      });
      sessionRef.current = null;
      setPubSubSession(null);
      setPubSubStatus("stopped");
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setPubSubBusy(false);
    }
  };

  const handleStartProfiler = async () => {
    setProfilerBusy(true);
    setError(null);
    const sessionId = createSessionId("profiler");
    try {
      const session = await startProfiler({
        connection_id: connectionId,
        session_id: sessionId,
      });
      if (!activeRef.current) {
        await stopProfiler({ connection_id: session.connection_id, session_id: session.session_id });
        return;
      }
      profilerSessionRef.current = session;
      setProfilerSession(session);
      setProfilerStatus("running");
      setProfilerEvents([]);
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setProfilerBusy(false);
    }
  };

  const handleStopProfiler = async () => {
    const session = profilerSessionRef.current;
    if (!session) {
      return;
    }

    setProfilerBusy(true);
    setError(null);
    try {
      await stopProfiler({
        connection_id: session.connection_id,
        session_id: session.session_id,
      });
      profilerSessionRef.current = null;
      setProfilerSession(null);
      setProfilerStatus("stopped");
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setProfilerBusy(false);
    }
  };

  const handlePublish = async () => {
    if (!publishChannel.trim() || !publishMessage) {
      setError("频道和消息不能为空。");
      return;
    }

    setPubSubBusy(true);
    setError(null);
    setPublishFeedback(null);
    try {
      const receivers = await publishPubSub({
        connection_id: connectionId,
        channel: publishChannel.trim(),
        message: publishMessage,
      });
      setPublishFeedback(`消息已发送，当前有 ${receivers} 个订阅者。`);
      setPublishMessage("");
    } catch (reason) {
      setError(toUserFacingObservabilityError(reason));
    } finally {
      setPubSubBusy(false);
    }
  };

  return (
    <section
      className="flex min-h-0 min-w-0 flex-1 flex-col gap-3.5 overflow-hidden"
      aria-label="运维观察"
      aria-busy={slowLogLoading || slowLogBusy || pubSubBusy || profilerBusy}
    >
      <Tabs value={tab} onValueChange={(value) => setTab(value as ObservabilityTab)} className="contents">
      <TabsList className="h-auto shrink-0 self-start" aria-label="运维观察模块">
        {observabilityTabs.map((item) => (
          <TabsTrigger key={item.value} value={item.value} disabled={isCluster} className="min-w-[150px] flex-col items-start gap-0.5 text-xs">
            {item.label}
            <small className="text-[10px] font-normal text-muted-foreground">{item.description}</small>
          </TabsTrigger>
        ))}
      </TabsList>

      {/* 三个面板的草稿和会话都由本页保存，切换时只渲染当前面板。 */}
      <TabsContent value={tab} className="mt-0 flex min-h-0 min-w-0 flex-1 flex-col gap-3.5 overflow-auto px-1 pb-1 pt-0.5 [&>*]:shrink-0">
        {isCluster && <p className={cn(dangerNoticeClass, "mt-4")}>Cluster Slow Log 节点作用域尚未支持；Pub/Sub 和 Profiler 同样不可用。可在命令工作台显式执行原生命令，其路由范围由驱动决定。</p>}

        {error ? <Toast kind="error" message={error} resetKey={errorToken} onClose={() => setError(null)} /> : null}

        {isCluster ? (
          <p className={emptyStateClass}>Cluster 观察功能需要明确的节点作用域，当前尚未开放。</p>
        ) : tab === "slowlog" ? (
          <SlowLogPanel
            config={slowLogConfig}
            count={slowLogCount}
            logs={slowLogs}
            loading={slowLogLoading}
            busy={slowLogBusy}
            maxLen={slowLogMaxLen}
            slowerThan={slowLogSlowerThan}
            onCountChange={setSlowLogCount}
            onMaxLenChange={setSlowLogMaxLen}
            onSlowerThanChange={setSlowLogSlowerThan}
            onRefresh={() => void refreshSlowLogs()}
            onClear={() => void handleClearSlowLogs()}
            onSaveConfig={() => void handleSaveSlowLogConfig()}
          />
        ) : tab === "pubsub" ? (
          <PubSubPanel
            key={`pubsub-${pubSubSession?.session_id ?? "idle"}`}
            activeSession={pubSubSession}
            busy={pubSubBusy}
            messages={pubSubMessages}
            pattern={topicPattern}
            publishChannel={publishChannel}
            publishFeedback={publishFeedback}
            publishFeedbackToken={publishFeedbackToken}
            publishMessage={publishMessage}
            status={pubSubStatus}
            topicText={topicText}
            onClearMessages={() => setPubSubMessages([])}
            onPatternChange={setTopicPattern}
            onPublish={() => void handlePublish()}
            onPublishChannelChange={setPublishChannel}
            onPublishMessageChange={setPublishMessage}
            onStart={() => void handleStartPubSub()}
            onStop={() => void handleStopPubSub()}
            onTopicTextChange={setTopicText}
          />
        ) : (
          <ProfilerPanel
            key={`profiler-${profilerSession?.session_id ?? "idle"}`}
            activeSession={profilerSession}
            busy={profilerBusy}
            events={profilerEvents}
            status={profilerStatus}
            onClearEvents={() => setProfilerEvents([])}
            onStart={() => void handleStartProfiler()}
            onStop={() => void handleStopProfiler()}
          />
        )}
      </TabsContent>
      </Tabs>
    </section>
  );
}

interface SlowLogPanelProps {
  config: SlowLogConfig | null;
  count: string;
  logs: SlowLogEntry[];
  loading: boolean;
  busy: boolean;
  maxLen: string;
  slowerThan: string;
  onCountChange: (value: string) => void;
  onMaxLenChange: (value: string) => void;
  onSlowerThanChange: (value: string) => void;
  onRefresh: () => void;
  onClear: () => void;
  onSaveConfig: () => void;
}

function SlowLogPanel({
  config,
  count,
  logs,
  loading,
  busy,
  maxLen,
  slowerThan,
  onCountChange,
  onMaxLenChange,
  onSlowerThanChange,
  onRefresh,
  onClear,
  onSaveConfig,
}: SlowLogPanelProps) {
  const [query, setQuery] = useState("");
  const filteredLogs = filterSlowLogs(logs, query);
  return (
    <div className="grid gap-3.5">
      <section className={panelClass} aria-labelledby="slow-log-title">
        <div className={panelHeadingClass}>
          <div>
            <p className={eyebrowClass}>SLOWLOG GET</p>
            <h3 id="slow-log-title">慢命令记录</h3>
          </div>
          <div className="flex flex-wrap items-end justify-end gap-2">
            <ExportButton label="导出 Slow Log CSV" disabled={loading || filteredLogs.length === 0} output={() => buildSlowLogExport(logs, "csv", query)} />
            <ExportButton label="导出 Slow Log JSON" disabled={loading || filteredLogs.length === 0} output={() => buildSlowLogExport(logs, "json", query)} />
            <div className="flex items-center gap-2 whitespace-nowrap text-[11px] text-muted-foreground">
              <span aria-hidden="true">读取数量</span>
              <OptionSelect
                aria-label="读取数量"
                value={count}
                disabled={busy}
                onChange={onCountChange}
                options={[
                  { value: "20", label: "20 条" },
                  { value: "50", label: "50 条" },
                  { value: "100", label: "100 条" },
                  { value: "-1", label: "全部" },
                ]}
              />
            </div>
            <Button variant="outline" size="compact" onClick={onRefresh} disabled={busy}>
              {loading || busy ? "刷新中…" : "刷新"}
            </Button>
            <Button variant="destructive-outline" size="compact" onClick={onClear} disabled={busy}>
              清空记录
            </Button>
          </div>
        </div>

        <p className={cn(helpClass, "m-0 mt-3.5")}>
          Redis 服务器维护环形慢日志；清空后只会影响当前实例的 Slow Log。
        </p>
        <FormField label="筛选慢日志" className="my-3">{(control) => <Input {...control} size="compact" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="命令、来源或客户端" />}</FormField>
        <p className={cn(helpClass, "m-0")}>仅导出当前筛选结果。命令参数可能包含敏感数据，请妥善保管导出文件。</p>

        {loading ? (
          <p role="status" className={statusNoticeClass}>
            正在读取 Slow Log…
          </p>
        ) : filteredLogs.length === 0 ? (
          <p className={emptyTextClass}>{logs.length === 0 ? "当前没有慢命令记录。" : "没有匹配的慢命令记录。"}</p>
        ) : (
          <div className={tableWrapClass}>
            <table className={cn(tableClass, "min-w-[760px] [&_:is(th,td)]:align-middle")}>
              <thead>
                <tr>
                  <th scope="col">时间</th>
                  <th scope="col">耗时</th>
                  <th scope="col">命令</th>
                  <th scope="col">来源</th>
                  <th scope="col">客户端</th>
                </tr>
              </thead>
              <tbody>
                {filteredLogs.map((entry) => (
                  <tr key={entry.id}>
                    <td>{formatSlowLogTime(entry.time)}</td>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{formatSlowLogDuration(entry.duration_us)}</td>
                    <td>
                      <code className="block whitespace-pre-wrap font-mono text-[11px] leading-relaxed [overflow-wrap:anywhere]">{entry.args.join(" ")}</code>
                    </td>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{entry.source || "不可用"}</td>
                    <td>{entry.client || "不可用"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className={panelClass} aria-labelledby="slow-log-config-title">
        <div className={panelHeadingClass}>
          <div>
            <p className={eyebrowClass}>CONFIG SET</p>
            <h3 id="slow-log-config-title">采集配置</h3>
          </div>
          <span className={metaClass}>
            {config ? `当前保留 ${config.slowlog_max_len} 条` : "配置不可用"}
          </span>
        </div>
        <div className="mt-4 grid grid-cols-2 gap-3">
          <FormField label="slowlog-max-len" hint={<>慢日志最多保留的记录数量。</>}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                type="number"
                min="0"
                step="1"
                value={maxLen}
                onChange={(event) => onMaxLenChange(event.target.value)}
                disabled={busy}
              />
            )}
          </FormField>
          <FormField label="slowlog-log-slower-than" hint={<>微秒阈值；0 表示记录所有命令，负数表示禁用。</>}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                type="number"
                step="1"
                value={slowerThan}
                onChange={(event) => onSlowerThanChange(event.target.value)}
                disabled={busy}
              />
            )}
          </FormField>
        </div>
        <div className="mt-4 flex items-center justify-between gap-3">
          <span className="text-[11px] text-muted-foreground">修改会立即写入 Redis 配置。</span>
          <Button size="compact" onClick={onSaveConfig} disabled={busy || loading}>
            保存配置
          </Button>
        </div>
      </section>
    </div>
  );
}

interface PubSubPanelProps {
  activeSession: PubSubSession | null;
  busy: boolean;
  messages: PubSubMessageEvent[];
  pattern: boolean;
  publishChannel: string;
  publishFeedback: string | null;
  publishFeedbackToken: unknown;
  publishMessage: string;
  status: string;
  topicText: string;
  onClearMessages: () => void;
  onPatternChange: (value: boolean) => void;
  onPublish: () => void;
  onPublishChannelChange: (value: string) => void;
  onPublishMessageChange: (value: string) => void;
  onStart: () => void;
  onStop: () => void;
  onTopicTextChange: (value: string) => void;
}

function PubSubPanel({
  activeSession,
  busy,
  messages,
  pattern,
  publishChannel,
  publishFeedback,
  publishFeedbackToken,
  publishMessage,
  status,
  topicText,
  onClearMessages,
  onPatternChange,
  onPublish,
  onPublishChannelChange,
  onPublishMessageChange,
  onStart,
  onStop,
  onTopicTextChange,
}: PubSubPanelProps) {
  const [query, setQuery] = useState("");
  const feed = usePausedFeed(messages, onClearMessages);
  const filteredMessages = filterPubSubMessages(feed.displayed, query);
  return (
    <div className="grid min-h-0 min-w-0 flex-[1_0_0] grid-rows-[auto_minmax(280px,1fr)] gap-4 text-xs">
      <div className="grid min-w-0 grid-cols-2 items-stretch gap-4">
        <section className={cn(panelClass, "flex flex-col gap-4")} aria-labelledby="pubsub-title">
          <div className="flex min-w-0 items-start justify-between gap-3">
            <div className={sectionTitleClass}>
              <h3 id="pubsub-title">消息订阅</h3>
              <p className="truncate" title={activeSession ? `会话 ${activeSession.session_id} · ${activeSession.topics.map((topic) => topic.name).join("、")}` : undefined}>
                {activeSession ? `已订阅 ${activeSession.topics.length} 个${pattern ? "模式" : "频道"} · ${activeSession.topics.map((topic) => topic.name).join("、")}` : "订阅频道，实时接收消息。"}
              </p>
            </div>
            <SessionStatus active={activeSession !== null} activeLabel="订阅中" status={status} />
          </div>
          <div className="flex min-w-0 flex-1 flex-col gap-3">
            <FormField label={<>频道或模式 <span className="ml-1 text-[11px] font-normal text-muted-foreground">每行一个</span></>} className="flex-1">
              {(control) => (
                <Textarea
                  {...control}
                  size="compact"
                  className="h-[68px] min-h-[68px] flex-1 font-mono"
                  aria-label="频道或模式"
                  value={topicText}
                  onChange={(event) => onTopicTextChange(event.target.value)}
                  disabled={busy || activeSession !== null}
                  rows={2}
                  placeholder={pattern ? "user:*\norder:*" : "events\nnotifications"}
                />
              )}
            </FormField>
            <div className="mt-auto flex min-w-0 items-center justify-between gap-3">
              <Checkbox
                  aria-label="按模式订阅"
                  checked={pattern}
                  onChange={(event) => onPatternChange(event.target.checked)}
                  disabled={busy || activeSession !== null}
                  className="text-xs"
                >按模式订阅<code className="ml-1 text-[11px] font-normal text-muted-foreground">user:*</code></Checkbox>
              {activeSession ? (
                <Button variant="destructive-outline" size="compact" onClick={onStop} disabled={busy}>
                  <Square />{busy ? "停止中…" : "停止订阅"}
                </Button>
              ) : (
                <Button size="compact" onClick={onStart} disabled={busy}>
                  <Play />{busy ? "启动中…" : "开始订阅"}
                </Button>
              )}
            </div>
          </div>
        </section>

        <section className={cn(panelClass, "flex flex-col gap-4")} aria-labelledby="pubsub-publish-title">
          <div className="flex min-w-0 items-start justify-between gap-3">
            <div className={sectionTitleClass}>
              <h3 id="pubsub-publish-title">发送消息</h3>
              <p>向指定频道发布一条消息。</p>
            </div>
            <Badge variant="outline" className="font-mono font-normal text-muted-foreground">PUBLISH</Badge>
          </div>
          <div className="flex min-w-0 flex-1 flex-col gap-3">
            <FormField label="频道">
              {(control) => (
                <Input
                  {...control}
                  size="compact"
                  value={publishChannel}
                  onChange={(event) => onPublishChannelChange(event.target.value)}
                  disabled={busy}
                  placeholder="例如 events"
                />
              )}
            </FormField>
            <div className="mt-auto flex min-w-0 items-end gap-2">
              <FormField label="消息" className="flex-1">
                {(control) => (
                  <Input
                    {...control}
                    size="compact"
                    value={publishMessage}
                    onChange={(event) => onPublishMessageChange(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                        event.preventDefault();
                        onPublish();
                      }
                    }}
                    disabled={busy}
                    placeholder="输入消息，按 Enter 发送"
                  />
                )}
              </FormField>
              <Button variant="outline" size="compact" onClick={onPublish} disabled={busy}>
                <Send />发送
              </Button>
            </div>
          </div>
          {publishFeedback ? <Toast kind="success" message={publishFeedback} resetKey={publishFeedbackToken} /> : null}
        </section>
      </div>

      <section className={cn(panelClass, "flex min-h-min flex-col overflow-hidden p-0 [&>*]:shrink-0")} aria-labelledby="pubsub-message-list-title">
        <div className="flex min-w-0 items-center justify-between gap-3 px-4 pb-3 pt-4">
          <div className="flex min-w-0 items-center gap-2 [&>h3]:m-0 [&>h3]:text-sm [&>h3]:font-semibold">
            <h3 id="pubsub-message-list-title">消息流</h3>
            <span className="min-w-[22px] rounded-sm bg-surface-subtle px-1.5 py-0.5 text-center text-[11px] tabular-nums text-muted-foreground">{filteredMessages.length}</span>
          </div>
          <span className="whitespace-nowrap text-[11px] text-muted-foreground">最新在前</span>
        </div>
        <StreamToolbar
          query={query}
          onQueryChange={setQuery}
          searchLabel="筛选消息"
          placeholder="频道、模式或消息内容"
          paused={feed.paused}
          onToggle={feed.toggle}
          onClear={feed.clear}
          clearDisabled={messages.length === 0 && feed.displayed.length === 0}
          exportLabel="导出消息 JSON"
          exportDisabled={filteredMessages.length === 0}
          output={() => buildPubSubExport(feed.displayed, query)}
        />
        {feed.paused && <p className="mx-4 mb-3 mt-0 flex items-center gap-2 rounded-sm bg-surface-subtle px-2.5 py-2 text-[11px] text-muted-foreground [&>svg]:size-3.5" role="status"><Pause />已暂停显示；后台继续接收，恢复后显示最新缓存。</p>}
        {filteredMessages.length === 0 ? (
          <StreamEmptyState
            icon={query.trim() ? Search : MessagesSquare}
            title={query.trim() ? "没有匹配的消息" : activeSession ? "等待频道消息" : "尚未接收消息"}
            description={query.trim() ? "试试其他关键词，或清空筛选条件。" : activeSession ? "收到消息后将自动显示在这里，也可以在上方发送一条消息。" : "在上方填写频道并开始订阅，消息将实时显示在这里。"}
          />
        ) : (
          <div className={cn(tableWrapClass, "m-0 h-0 max-h-[520px] min-h-40 flex-auto overflow-auto border-t border-border p-0")}>
            <table className={cn(tableClass, "min-w-[560px] table-fixed [&_:is(th,td):first-child]:pl-4 [&_:is(th,td):last-child]:pr-4 [&_:is(th,td)]:align-middle [&_:is(th,td)]:[overflow-wrap:anywhere] [&_tbody_tr:hover]:bg-surface-muted [&_thead_th]:sticky [&_thead_th]:top-0 [&_thead_th]:z-[1]")} aria-label="频道消息">
              <colgroup><col className="w-[124px]" /><col className="w-[20%]" /><col className="w-[16%]" /><col /></colgroup>
              <thead>
                <tr>
                  <th scope="col">时间</th>
                  <th scope="col">频道</th>
                  <th scope="col">匹配模式</th>
                  <th scope="col">消息</th>
                </tr>
              </thead>
              <tbody>
                {[...filteredMessages].reverse().map((message, index) => (
                  <tr key={`${message.received_at_ms}-${message.channel}-${index}`}>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{formatPubSubTime(message.received_at_ms)}</td>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{message.channel}</td>
                    <td><span className={cn(tagClass, "px-1.5 py-px normal-case text-muted-foreground bg-surface-subtle")}>{message.pattern || "直接订阅"}</span></td>
                    <td><code className="block whitespace-pre-wrap font-mono text-[11px] leading-relaxed [overflow-wrap:anywhere]">{message.message}</code></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t border-border px-4 py-2.5 text-[11px] text-muted-foreground">
          <span>缓存 {messages.length.toLocaleString()} / 5,000 条 · 显示 {filteredMessages.length.toLocaleString()} 条</span>
          <span>仅导出筛选后的可见消息；可能含敏感数据，不会自动保存。</span>
        </div>
      </section>
    </div>
  );
}

interface ProfilerPanelProps {
  activeSession: ProfilerSession | null;
  busy: boolean;
  events: ProfilerEvent[];
  status: string;
  onClearEvents: () => void;
  onStart: () => void;
  onStop: () => void;
}

function ProfilerPanel({
  activeSession,
  busy,
  events,
  status,
  onClearEvents,
  onStart,
  onStop,
}: ProfilerPanelProps) {
  const running = activeSession !== null && status === "running";
  const [query, setQuery] = useState("");
  const feed = usePausedFeed(events, onClearEvents);
  const filteredEvents = filterProfilerEvents(feed.displayed, query);

  return (
    <div className="grid min-h-0 min-w-0 flex-[1_0_0] grid-rows-[auto_minmax(280px,1fr)] gap-4 text-xs">
      <section className={panelClass} aria-labelledby="profiler-title">
        <div className="flex min-w-0 items-center justify-between gap-3 [&>div:nth-child(2)]:flex-1">
          <span className="grid size-9 shrink-0 place-items-center rounded-md border border-border bg-surface-subtle text-muted-foreground [&>svg]:size-[18px]"><Activity /></span>
          <div className={sectionTitleClass}>
            <h3 id="profiler-title">实时命令监控</h3>
            <p>实时查看当前实例的命令、来源与数据库。</p>
          </div>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <SessionStatus active={running} activeLabel="监控中" status={status} />
            {running ? (
              <Button variant="destructive-outline" size="compact" onClick={onStop} disabled={busy}>
                <Square />{busy ? "停止中…" : "停止监控"}
              </Button>
            ) : (
              <Button size="compact" onClick={onStart} disabled={busy}>
                <Play />{busy ? "启动中…" : "开始监控"}
              </Button>
            )}
          </div>
        </div>
        <div className="mt-4 flex items-start gap-2 rounded-r-sm border-l-2 border-input bg-surface-subtle px-3 py-2.5 text-[11px] leading-relaxed text-muted-foreground [&>p]:m-0 [&>svg]:mt-0.5 [&>svg]:size-3.5 [&>svg]:shrink-0" role="note">
          <Info />
          <p>MONITOR 会接收当前实例的全部命令，可能影响 Redis 性能；生产环境请谨慎使用。</p>
        </div>
        {activeSession ? <p className="mb-0 mt-2.5 min-w-0 truncate font-mono text-[11px] text-muted-foreground" title={activeSession.session_id}>当前会话 · {activeSession.session_id}</p> : null}
      </section>

      <section className={cn(panelClass, "flex min-h-min flex-col overflow-hidden p-0 [&>*]:shrink-0")} aria-labelledby="profiler-event-list-title">
        <div className="flex min-w-0 items-center justify-between gap-3 px-4 pb-3 pt-4">
          <div className="flex min-w-0 items-center gap-2 [&>h3]:m-0 [&>h3]:text-sm [&>h3]:font-semibold">
            <h3 id="profiler-event-list-title">命令流</h3>
            <span className="min-w-[22px] rounded-sm bg-surface-subtle px-1.5 py-0.5 text-center text-[11px] tabular-nums text-muted-foreground">{filteredEvents.length}</span>
          </div>
          <span className="whitespace-nowrap text-[11px] text-muted-foreground">最新在前</span>
        </div>
        <StreamToolbar
          query={query}
          onQueryChange={setQuery}
          searchLabel="筛选命令"
          placeholder="命令、来源或 DB 编号"
          paused={feed.paused}
          onToggle={feed.toggle}
          onClear={feed.clear}
          clearDisabled={events.length === 0 && feed.displayed.length === 0}
          exportLabel="导出 Profiler LOG"
          exportDisabled={filteredEvents.length === 0}
          output={() => buildProfilerExport(feed.displayed, query)}
        />
        {feed.paused && <p className="mx-4 mb-3 mt-0 flex items-center gap-2 rounded-sm bg-surface-subtle px-2.5 py-2 text-[11px] text-muted-foreground [&>svg]:size-3.5" role="status"><Pause />已暂停显示；后台继续接收，MONITOR 仍在运行。恢复后显示最新缓存。</p>}
        {filteredEvents.length === 0 ? (
          <StreamEmptyState
            icon={query.trim() ? Search : Activity}
            title={query.trim() ? "没有匹配的命令" : running ? "等待命令执行" : "尚未采集命令"}
            description={query.trim() ? "试试其他关键词，或清空筛选条件。" : running ? "当前实例收到命令后，执行记录将自动显示在这里。" : "点击「开始监控」，查看当前实例的实时命令。"}
          />
        ) : (
          <div className={cn(tableWrapClass, "m-0 h-0 max-h-[520px] min-h-40 flex-auto overflow-auto border-t border-border p-0")}>
            <table className={cn(tableClass, "table-fixed [&_:is(th,td):first-child]:pl-4 [&_:is(th,td):last-child]:pr-4 [&_:is(th,td)]:align-middle [&_:is(th,td)]:[overflow-wrap:anywhere] [&_tbody_tr:hover]:bg-surface-muted [&_thead_th]:sticky [&_thead_th]:top-0 [&_thead_th]:z-[1] min-w-[640px]")} aria-label="实时命令">
              <colgroup><col className="w-[160px]" /><col className="w-[76px]" /><col className="w-[22%]" /><col /></colgroup>
              <thead>
                <tr>
                  <th scope="col">时间</th>
                  <th scope="col">数据库</th>
                  <th scope="col">来源</th>
                  <th scope="col">命令</th>
                </tr>
              </thead>
              <tbody>
                {[...filteredEvents].reverse().map((event, index) => (
                  <tr key={`${event.received_at_ms}-${event.session_id}-${index}`}>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{formatProfilerTime(event.time)}</td>
                    <td><span className={cn(tagClass, "px-1.5 py-px normal-case text-muted-foreground bg-surface-subtle")}>DB{event.database}</span></td>
                    <td className={cn(metaClass, "whitespace-nowrap")}>{event.source}</td>
                    <td><code className="block whitespace-pre-wrap font-mono text-[11px] leading-relaxed [overflow-wrap:anywhere]">{formatProfilerCommand(event.args)}</code></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t border-border px-4 py-2.5 text-[11px] text-muted-foreground">
          <span>缓存 {events.length.toLocaleString()} / 10,000 条 · 显示 {filteredEvents.length.toLocaleString()} 条</span>
          <span>仅导出筛选后的可见命令；参数可能含敏感数据，不会自动保存。</span>
        </div>
      </section>
    </div>
  );
}

interface StreamToolbarProps {
  query: string;
  onQueryChange: (value: string) => void;
  searchLabel: string;
  placeholder: string;
  paused: boolean;
  onToggle: () => void;
  onClear: () => void;
  clearDisabled: boolean;
  exportLabel: string;
  exportDisabled: boolean;
  output: () => ObservabilityExport;
}

function StreamToolbar({ query, onQueryChange, searchLabel, placeholder, paused, onToggle, onClear, clearDisabled, exportLabel, exportDisabled, output }: StreamToolbarProps) {
  return (
    <div className="flex min-w-0 flex-wrap items-end justify-between gap-x-4 gap-y-3 px-4 pb-3.5">
      <label className="flex min-w-40 max-w-[420px] flex-[1_1_240px] flex-col gap-1.5">
        <span className="text-[11px] text-muted-foreground">{searchLabel}</span>
        <span className="relative min-w-0 [&>input]:pl-8 [&>svg]:pointer-events-none [&>svg]:absolute [&>svg]:left-2.5 [&>svg]:top-1/2 [&>svg]:size-3.5 [&>svg]:-translate-y-1/2 [&>svg]:text-muted-foreground">
          <Search />
          <Input size="compact" value={query} onChange={(event) => onQueryChange(event.target.value)} placeholder={placeholder} />
        </span>
      </label>
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <Button variant="outline" size="compact" onClick={onToggle} aria-pressed={paused}>
          {paused ? <Play /> : <Pause />}{paused ? "恢复显示" : "暂停显示"}
        </Button>
        <ExportButton label={exportLabel} disabled={exportDisabled} output={output} icon />
        <Button variant="ghost" size="compact" onClick={onClear} disabled={clearDisabled}>
          <Trash2 />清空视图
        </Button>
      </div>
    </div>
  );
}

function SessionStatus({ active, activeLabel, status }: { active: boolean; activeLabel: string; status: string }) {
  return (
    <Badge role="status" variant={active ? "success" : "outline"} className="shrink-0 gap-1.5 whitespace-nowrap font-medium">
      <span className="size-1.5 shrink-0 rounded-full border border-current" aria-hidden="true" />
      {active ? activeLabel : status === "stopped" ? "已停止" : "未启动"}
    </Badge>
  );
}

function StreamEmptyState({ icon: Icon, title, description }: { icon: LucideIcon; title: string; description: string }) {
  return (
    <div className="flex min-h-[150px] flex-1 flex-col items-center justify-center gap-2 border-t border-border px-5 py-7 text-center [&>h4]:m-0 [&>h4]:text-xs [&>h4]:font-medium [&>p]:m-0 [&>p]:max-w-[44ch] [&>p]:text-xs [&>p]:leading-relaxed [&>p]:text-muted-foreground">
      <span className="mb-0.5 grid size-9 place-items-center rounded-md bg-surface-subtle text-muted-foreground [&>svg]:size-[18px]"><Icon /></span>
      <h4>{title}</h4>
      <p>{description}</p>
    </div>
  );
}

function createSessionId(prefix = "pubsub"): string {
  if (typeof globalThis.crypto?.randomUUID === "function") {
    return globalThis.crypto.randomUUID();
  }
  return `${prefix}-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

function ExportButton({ label, disabled, output, icon = false }: { label: string; disabled: boolean; output: () => ObservabilityExport; icon?: boolean }) {
  const [error, setError, errorToken] = useFeedbackState(false);
  return <>
    <Button variant="ghost" size="compact" disabled={disabled} onClick={() => {
      setError(false);
      try { downloadObservabilityExport(output()); } catch { setError(true); }
    }}>{icon && <Download />}{label}</Button>
    {error ? <Toast kind="error" message="无法下载文件，请重试。" resetKey={errorToken} onClose={() => setError(false)} /> : null}
  </>;
}

export default ObservabilityPage;
