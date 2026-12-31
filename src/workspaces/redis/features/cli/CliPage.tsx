import { useEffect, useRef, useState } from "react";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { closeCliSession, executeCliCommand, openCliSession, type CliSessionInput } from "./cliApi";
import { appendCliTranscript, cliError, type CliTranscriptEntry } from "./cliState";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { eyebrowClass, helpClass, pageDescriptionClass, pageHeadingClass } from "../../components/classNames";

interface CliPageProps { connectionId: string; database: number; isCluster?: boolean }

export default function CliPage({ connectionId, database, isCluster = false }: CliPageProps) {
  const [version, setVersion] = useState(0);
  return <CliSessionView key={`${connectionId}:${database}:${isCluster}:${version}`} connectionId={connectionId} database={database} isCluster={isCluster} onRestart={() => setVersion((current) => current + 1)} />;
}

function CliSessionView({ connectionId, database, isCluster = false, onRestart }: CliPageProps & { onRestart: () => void }) {
  const sessionRef = useRef<CliSessionInput | null>(null);
  const [status, setStatus] = useState<"opening" | "ready" | "closed">("opening");
  const [command, setCommand] = useState("");
  const [busy, setBusy] = useState(false);
  const [entries, setEntries] = useState<CliTranscriptEntry[]>([]);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const active = useRef(true);
  const inFlight = useRef(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    // StrictMode replays effects: each lifetime must own a distinct backend session.
    const session = { connection_id: connectionId, session_id: crypto.randomUUID() };
    sessionRef.current = session;
    let disposed = false;
    active.current = true;
    void openCliSession(session).then(() => {
      if (disposed || sessionRef.current !== session) { void closeCliSession(session).catch(() => undefined); return; }
      setStatus("ready");
    }).catch((reason) => {
      if (!disposed && sessionRef.current === session) { setStatus("closed"); setError(cliError(reason)); }
    });
    return () => {
      disposed = true;
      active.current = false;
      if (sessionRef.current === session) sessionRef.current = null;
      void closeCliSession(session).catch(() => undefined);
    };
  }, [connectionId, setError]);

  useEffect(() => { if (status === "ready" && !busy) inputRef.current?.focus(); }, [status, busy]);

  const execute = async () => {
    const session = sessionRef.current;
    if (!session || status !== "ready" || inFlight.current || !command.trim()) return;
    const raw = command.trim();
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      const reply = await executeCliCommand({ ...session, command: raw });
      if (!active.current || sessionRef.current !== session) return;
      const output = reply.error_code ? cliError({ code: reply.error_code })
        : typeof reply.result?.value === "string" ? reply.result.value
        : JSON.stringify(reply.result?.value, null, 2) ?? "null";
      setEntries((current) => appendCliTranscript(current, { command: raw, output, error: reply.error_code !== null }));
      setCommand("");
      if (reply.session_closed) setStatus("closed");
    } catch (reason) {
      if (!active.current || sessionRef.current !== session) return;
      const message = cliError(reason);
      setEntries((current) => appendCliTranscript(current, { command: raw, output: message, error: true }));
      if (message.startsWith("CONNECTION_FAILED") || message.startsWith("IPC_ERROR")) {
        setStatus("closed");
        void closeCliSession(session).catch(() => undefined);
      }
    } finally {
      inFlight.current = false;
      if (active.current) setBusy(false);
    }
  };

  const close = async () => {
    const session = sessionRef.current;
    sessionRef.current = null;
    setStatus("closed");
    if (!session) return;
    try { await closeCliSession(session); } catch (reason) { if (active.current) setError(cliError(reason)); }
  };

  return <section className="grid min-w-0 gap-3" aria-label="独立 CLI 工作区">
    <div className={pageHeadingClass}>
      <div><p className={eyebrowClass}>PERSISTENT REDIS SESSION</p><h2>CLI</h2>
        <p className={pageDescriptionClass}>{isCluster
          ? "Cluster 普通命令按键槽路由；不支持 MULTI/EXEC、WATCH、SELECT 等连接状态命令。"
          : `独立持久连接 · 初始 DB${database} · MULTI/EXEC、WATCH 和 SELECT 状态仅在当前 CLI 会话保留。`}</p>
      </div>
      <div className="flex flex-wrap gap-2">
        <Button variant="ghost" size="compact" disabled={entries.length === 0} onClick={() => setEntries([])}>清空终端</Button>
        {status === "closed" ? <Button size="compact" onClick={onRestart}>重新连接 CLI</Button>
          : <Button variant="destructive-outline" size="compact" onClick={() => void close()}>关闭 CLI</Button>}
      </div>
    </div>
    <p className={cn(helpClass, "m-0")}>不自动保存命令或输出；内容可能含敏感数据。最多保留 200 条 / 2 MiB，单次输出上限 256 KiB。{isCluster ? "离开页面会关闭当前路由会话。" : "离开页面会关闭会话并丢弃未提交事务。"}</p>
    <p className={cn(helpClass, "m-0")}>每条命令最多等待 5 秒；超时会丢弃连接且不会自动重试。{isCluster ? "订阅与 MONITOR 在 Cluster 中不支持。" : "订阅与 MONITOR 请使用运维观察。"}</p>
    {error ? <Toast kind="error" message={error} resetKey={errorToken} onClose={() => setError(null)} /> : null}
    <div className="h-[min(60vh,620px)] min-h-[260px] overflow-auto rounded-md border border-border bg-surface p-4 font-mono text-xs leading-[1.7]" role="log" aria-label="CLI 输出" aria-live="polite">
      {entries.length === 0 ? <p>Redis CLI · {status === "opening" ? "连接中…" : status === "closed" ? "会话已关闭" : "连接就绪"}</p> : null}
      {entries.map((entry, index) => <div key={index} className="mb-3.5">
        <div className="text-primary [overflow-wrap:anywhere]"><span aria-hidden="true">redis&gt; </span>{entry.command}</div><pre className={cn("mb-0 mt-1 whitespace-pre-wrap font-[inherit] [overflow-wrap:anywhere]", entry.error && "text-[var(--status-danger-text)]")}>{entry.output}</pre>
      </div>)}
    </div>
    <form className="flex items-end gap-3" onSubmit={(event) => { event.preventDefault(); void execute(); }}>
      <FormField label="CLI 命令" className="flex-1">{(control) => <Input {...control} size="compact" data-primary-input="cli" className="font-mono" ref={inputRef} value={command} onChange={(event) => setCommand(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void execute(); } }} disabled={status !== "ready" || busy} placeholder="输入 Redis 命令，按 Enter 执行" />}</FormField>
      <Button size="compact" type="submit" disabled={status !== "ready" || busy || !command.trim()}>{busy ? "执行中…" : "执行命令"}</Button>
    </form>
  </section>;
}
