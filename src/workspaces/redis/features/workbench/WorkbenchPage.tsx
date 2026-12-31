import { useEffect, useLayoutEffect, useRef, useState } from "react";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";

import {
  executeCommand,
  executeCommands,
  getCommandCatalog,
  listCommandHistory,
  saveCommandHistory,
  deleteCommandHistory,
  clearCommandHistory,
} from "../../lib/tauri";
import type {
  CommandDefinition,
  CommandDisplayFormat,
  CommandExecutionItem,
  CommandHistoryEntry,
} from "../../lib/types";
import CommandInput from "./CommandInput";
import CommandResult from "./CommandResult";
import CommandSuggestions, { CommandParameterHelp, currentCommandDefinition, currentCommandLine, filterCommandCatalog } from "./CommandSuggestions";
import {
  initialWorkbenchPageState,
  isCommandReady,
  normalizeCommand,
  normalizeCommandList,
  normalizeWorkbenchError,
  type WorkbenchPageState,
} from "./workbenchState";
import {
  filterHistoryEntry,
  historyEntriesFromExecution,
  prependHistoryEntries,
} from "./workbenchHistory";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { cn } from "@/lib/utils";
import { dangerNoticeClass, emptyTextClass, eyebrowClass, helpClass, metaClass, pageDescriptionClass, pageHeadingClass, panelClass, panelHeadingClass, statusNoticeClass } from "../../components/classNames";

interface WorkbenchPageProps {
  connectionId: string | null;
  defaultFormat?: CommandDisplayFormat;
  defaultContinueOnError?: boolean;
  initialCommand?: string;
  onCommandConsumed?: () => void;
}

export function WorkbenchPage({
  connectionId,
  defaultFormat = "text",
  defaultContinueOnError = false,
  initialCommand,
  onCommandConsumed,
}: WorkbenchPageProps) {
  const [state, setState] = useState<WorkbenchPageState>(() => ({
    ...initialWorkbenchPageState,
    format: defaultFormat,
    continueOnError: defaultContinueOnError,
  }));
  const [suggestionIndex, setSuggestionIndex] = useState(-1);
  const [cursor, setCursor] = useState(0);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [historyError, setHistoryError, historyErrorToken] = useFeedbackState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const pendingSelectionRef = useRef<number | null>(null);
  const historyQueueRef = useRef<Promise<unknown>>(Promise.resolve());
  const mountedRef = useRef(false);
  const requestRef = useRef(0);

  const normalizedConnectionId = connectionId?.trim() ?? "";
  const hasConnection = normalizedConnectionId.length > 0;
  const suggestions = filterCommandCatalog(state.command, state.catalog, cursor);
  const commandHelp = currentCommandDefinition(state.command, cursor, state.catalog);

  useLayoutEffect(() => {
    const position = pendingSelectionRef.current;
    if (position === null) return;
    pendingSelectionRef.current = null;
    inputRef.current?.focus();
    inputRef.current?.setSelectionRange(position, position);
  }, [state.command]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      requestRef.current += 1;
    };
  }, []);

  useEffect(() => {
    const requestId = requestRef.current + 1;
    requestRef.current = requestId;
    setSuggestionIndex(-1);
    setCursor(0);
    setHistoryBusy(false);
    setHistoryError(null);
    setState({
      ...initialWorkbenchPageState,
      format: defaultFormat,
      continueOnError: defaultContinueOnError,
      catalogLoading: true,
    });

    void getCommandCatalog()
      .then((catalog) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setState((current) => ({ ...current, catalog, catalogLoading: false }));
        }
      })
      .catch((caught) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setState((current) => ({ ...current, catalogLoading: false }));
          setHistoryError(normalizeWorkbenchError(caught).message);
        }
      });

    if (normalizedConnectionId.length === 0) {
      return;
    }

    void listCommandHistory(normalizedConnectionId)
      .then((history) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setState((current) => ({ ...current, history }));
        }
      })
      .catch((caught) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setHistoryError(normalizeWorkbenchError(caught).message);
        }
      });
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 只在切换连接时重置并读取历史
  }, [normalizedConnectionId]);

  useEffect(() => {
    if (initialCommand === undefined) {
      return;
    }
    setSuggestionIndex(-1);
    setCursor(initialCommand.length);
    setState((current) => ({
      ...current,
      command: initialCommand,
      commands: normalizeCommandList(initialCommand),
      error: null,
    }));
    onCommandConsumed?.();
  }, [initialCommand, onCommandConsumed]);

  const handleSuggestionSelect = (suggestion: CommandDefinition) => {
    const line = currentCommandLine(state.command, cursor);
    const indentation = line.text.match(/^\s*/)?.[0] ?? "";
    const trailing = line.text.endsWith("\r") ? "\r" : "";
    const command = state.command.slice(0, line.start) + indentation + suggestion.name + trailing + state.command.slice(line.end);
    const nextCursor = line.start + indentation.length + suggestion.name.length;
    pendingSelectionRef.current = nextCursor;
    setCursor(nextCursor);
    setSuggestionIndex(-1);
    setState((current) => ({
      ...current,
      command,
      commands: normalizeCommandList(command),
      error: null,
    }));
  };

  const handleCommandKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (suggestions.length === 0) {
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setSuggestionIndex((current) => (current + 1) % suggestions.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setSuggestionIndex((current) =>
        current <= 0 ? suggestions.length - 1 : current - 1,
      );
    } else if (event.key === "Enter" && !event.ctrlKey && !event.metaKey && suggestionIndex >= 0) {
      event.preventDefault();
      handleSuggestionSelect(suggestions[suggestionIndex]);
    }
  };

  const persistHistory = async (
    activeConnectionId: string,
    history: WorkbenchPageState["history"],
    requestId: number,
  ) => {
    try {
      const pending = historyQueueRef.current.catch(() => undefined).then(() =>
        saveCommandHistory({
          connection_id: activeConnectionId,
          entries: history.filter((entry) => filterHistoryEntry(entry.command)),
        }),
      );
      historyQueueRef.current = pending;
      await pending;
    } catch (caught) {
      if (mountedRef.current && requestRef.current === requestId) {
        setHistoryError(normalizeWorkbenchError(caught).message);
      }
    }
  };

  const handleExecute = async () => {
    if (
      normalizedConnectionId.length === 0 ||
      !isCommandReady(connectionId, state.command) ||
      state.loading
      || historyBusy
    ) {
      return;
    }

    const activeConnectionId = normalizedConnectionId;
    const command = normalizeCommand(state.command);
    const commands = normalizeCommandList(command);
    if (commands.length === 0) {
      return;
    }
    const requestId = requestRef.current + 1;
    requestRef.current = requestId;
    setHistoryError(null);
    setState((current) => ({
      ...current,
      command,
      commands,
      loading: true,
      result: null,
      batchResults: [],
      error: null,
    }));

    try {
      let items: CommandExecutionItem[];
      let singleResult = null;
      if (commands.length === 1) {
        singleResult = await executeCommand({
          connection_id: activeConnectionId,
          command: commands[0],
        });
        items = [{ command: commands[0], result: singleResult, error_code: null }];
      } else {
        items = await executeCommands({
          connection_id: activeConnectionId,
          commands,
          continue_on_error: state.continueOnError,
        });
      }

      if (!mountedRef.current || requestRef.current !== requestId) {
        return;
      }
      const newHistory = historyEntriesFromExecution(activeConnectionId, items);
      const nextHistory = prependHistoryEntries(state.history, newHistory);
      setState((current) => ({
        ...current,
        result: singleResult,
        resultCommand: singleResult ? commands[0] : "",
        batchResults: singleResult ? [] : items,
        history: nextHistory,
        error: null,
        loading: false,
      }));
      void persistHistory(activeConnectionId, nextHistory, requestId);
    } catch (caught) {
      if (!mountedRef.current || requestRef.current !== requestId) {
        return;
      }
      setState((current) => ({
        ...current,
        result: null,
        batchResults: [],
        error: normalizeWorkbenchError(caught),
        loading: false,
      }));
    }
  };

  const handleHistorySelect = (command: string) => {
    setCursor(command.length);
    setState((current) => ({
      ...current,
      command,
      commands: normalizeCommandList(command),
      error: null,
    }));
  };

  const handleCommandChange = (command: string) => {
    setCursor(command.length);
    setSuggestionIndex(-1);
    setState((current) => ({
      ...current,
      command,
      commands: normalizeCommandList(command),
      error: null,
    }));
  };

  const handleDeleteHistory = async (entry?: CommandHistoryEntry) => {
    if (!hasConnection || historyBusy || state.loading) return;
    const requestId = requestRef.current;
    const activeConnectionId = normalizedConnectionId;
    setHistoryBusy(true);
    setHistoryError(null);
    const pending = historyQueueRef.current.catch(() => undefined).then(() => entry
      ? deleteCommandHistory({ connection_id: activeConnectionId, command: entry.command, created_at: entry.created_at })
      : clearCommandHistory({ connection_id: activeConnectionId }));
    historyQueueRef.current = pending;
    try {
      await pending;
      if (mountedRef.current && requestRef.current === requestId) {
        setState((current) => ({ ...current, history: entry
          ? current.history.filter((item) => item.command !== entry.command || item.created_at !== entry.created_at)
          : [] }));
      }
    } catch (caught) {
      if (mountedRef.current && requestRef.current === requestId) {
        setHistoryError(normalizeWorkbenchError(caught).message);
      }
    } finally {
      if (mountedRef.current && requestRef.current === requestId) setHistoryBusy(false);
    }
  };

  const canExecute = isCommandReady(connectionId, state.command) && !historyBusy;

  return (
    <section
      className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden [&>*]:shrink-0"
      aria-labelledby="workbench-page-title"
      aria-busy={state.loading}
    >
      <div className={pageHeadingClass}>
        <div>
          <p className={eyebrowClass}>COMMAND WORKSPACE</p>
          <h2 id="workbench-page-title">Workbench</h2>
          <p className={pageDescriptionClass}>
            执行单条或多条 Redis 命令，查看结构化结果；命令目录和历史只使用本地资源。
          </p>
        </div>
        <span className={cn(metaClass, "pt-1")}>
          {hasConnection ? `连接：${normalizedConnectionId}` : "未连接"}
        </span>
      </div>

      {!hasConnection ? (
        <p role="status" aria-live="polite" className={dangerNoticeClass}>
          请先连接 Redis，再执行命令。
        </p>
      ) : null}
      {historyError ? <Toast kind="error" message={historyError} resetKey={historyErrorToken} onClose={() => setHistoryError(null)} /> : null}
      {state.loading ? (
        <p role="status" aria-live="polite" className={statusNoticeClass}>
          执行中…
        </p>
      ) : null}

      <div className="grid min-h-0 min-w-0 flex-[1_1_0] grid-cols-[minmax(300px,0.74fr)_minmax(0,1.26fr)] grid-rows-[minmax(0,1fr)] items-stretch gap-3 overflow-hidden max-[1080px]:grid-cols-[minmax(250px,0.85fr)_minmax(0,1.15fr)]">
        <div className="relative flex min-h-0 min-w-0 flex-col gap-3 overflow-auto overscroll-contain [&>*]:shrink-0">
          <section className={cn(panelClass, "flex min-h-0 grow flex-col")} aria-labelledby="command-input-title">
            <div className={cn(panelHeadingClass, "flex-wrap")}>
              <div>
                <p className={eyebrowClass}>COMMAND</p>
                <h2 id="command-input-title">输入命令</h2>
              </div>
              <span className={cn(helpClass, "m-0")}>
                {state.catalogLoading ? "加载本地目录…" : "支持多行批量执行"}
              </span>
            </div>
            <CommandInput
              inputRef={inputRef}
              onCursorChange={(position) => { if (position !== cursor) { setCursor(position); setSuggestionIndex(-1); } }}
              value={state.command}
              canExecute={canExecute}
              loading={state.loading}
              onChange={handleCommandChange}
              onKeyDown={handleCommandKeyDown}
              onSubmit={() => void handleExecute()}
            />
            <CommandSuggestions
              suggestions={suggestions}
              activeIndex={suggestionIndex}
              onSelect={handleSuggestionSelect}
            />
            <CommandParameterHelp command={commandHelp} />
            <Checkbox
              checked={state.continueOnError}
              onChange={(event) =>
                setState((current) => ({ ...current, continueOnError: event.target.checked }))
              }
              disabled={state.loading}
              className="mt-2.5 text-xs text-muted-foreground"
            >
              批量命令遇错后继续
            </Checkbox>
          </section>

          <section className={cn(panelClass, "flex min-h-0 flex-col")} aria-labelledby="command-history-title">
            <div className={cn(panelHeadingClass, "flex-wrap")}>
              <div>
                <p className={eyebrowClass}>HISTORY</p>
                <h2 id="command-history-title">命令历史</h2>
              </div>
              <span className={cn(helpClass, "m-0")}>仅保存只读命令，不保存结果</span>
              <Button variant="ghost" size="compact" disabled={historyBusy || state.loading || state.history.length === 0} onClick={() => void handleDeleteHistory()}>清空历史</Button>
            </div>
            {state.history.length > 0 ? (
              <ol className="-mx-1 mb-0 mt-3.5 grid list-none gap-1 px-1" aria-label="命令历史">
                {state.history.map((entry, index) => (
                  <li className="flex items-center gap-1.5" key={`${entry.created_at}-${index}`}>
                    <button
                      type="button"
                      className="flex min-h-10 w-full min-w-0 cursor-pointer items-center justify-between gap-2.5 rounded-sm border border-transparent bg-surface-muted px-2.5 py-1.5 text-left text-foreground transition-colors hover:border-primary hover:bg-accent focus-visible:border-primary"
                      onClick={() => handleHistorySelect(entry.command)}
                      aria-label={`回填命令 ${entry.command}`}
                    >
                      <code className="min-w-0 truncate">{entry.command}</code>
                      <time className={cn(metaClass, "shrink-0")} dateTime={entry.created_at}>
                        {new Date(entry.created_at).toLocaleTimeString("zh-CN", {
                          hour: "2-digit",
                          minute: "2-digit",
                          second: "2-digit",
                        })}
                      </time>
                    </button>
                    <Button variant="ghost" size="compact" disabled={historyBusy || state.loading} aria-label={`删除历史 ${entry.command}`} onClick={() => void handleDeleteHistory(entry)}>删除</Button>
                  </li>
                ))}
              </ol>
            ) : (
              <p className={emptyTextClass}>执行过的命令会按最近顺序显示。</p>
            )}
          </section>
        </div>

        <CommandResult
          command={state.resultCommand}
          result={state.result}
          batchResults={state.batchResults}
          format={state.format}
          onFormatChange={(format) => setState((current) => ({ ...current, format }))}
          error={state.error}
        />
      </div>
    </section>
  );
}

export default WorkbenchPage;
