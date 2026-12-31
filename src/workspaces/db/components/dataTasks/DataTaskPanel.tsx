import { useCallback, useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useDataTaskStore } from "../../stores/dataTaskStore";
import { dataTaskErrorMessage, getDataTask } from "../../services/dataTasks";
import {
  describeDataTaskProgress,
  formatDataCount,
  isDataTaskTerminal,
  dataTaskPercent,
} from "../../utils/dataTaskProgress";
import type { DataTaskKind, DataTaskSeed } from "../../types/dataTasks";
import { OptionSelect } from "@/components/ui/option-select";
import {
  DataTaskWizard,
  endpointsKey,
  type DataTaskDraft,
} from "./DataTaskWizard";
import { DataSyncPreview } from "./DataSyncPreview";
import { requiredPreviewConfirmations } from "../../utils/dataTaskCapabilities";
import { DataTransferPreview } from "./DataTransferPreview";
import { DataTaskResult } from "./DataTaskResult";
export interface DataTaskPanelProps {
  open: boolean;
  onClose: () => void;
  kind: DataTaskKind;
  seed?: DataTaskSeed;
}
export function DataTaskPanel({
  open,
  onClose,
  kind,
  seed,
}: DataTaskPanelProps) {
  const tasks = useDataTaskStore((s) => s.tasks);
  const invalidatedIds = useDataTaskStore((s) => s.invalidatedTaskIds);
  const selectedId = useDataTaskStore((s) => s.selectedTaskId);
  const task = selectedId ? tasks[selectedId] : undefined;
  const [error, setError] = useState<string | null>(null);
  const [accepted, setAccepted] = useState<string[]>([]);
  const [pending, setPending] = useState(false);
  const [now, setNow] = useState(Date.now());
  const [wizardKey, setWizardKey] = useState(0);
  const wizardContext = JSON.stringify([kind, seed]);
  const [savedDraft, setSavedDraft] = useState<{
    context: string;
    draft: DataTaskDraft;
  }>();
  const draft =
    savedDraft?.context === wizardContext ? savedDraft.draft : undefined;
  const saveDraft = useCallback(
    (next: DataTaskDraft) =>
      setSavedDraft({ context: wizardContext, draft: next }),
    [wizardContext]
  );
  useEffect(() => {
    if (!open) return;
    void useDataTaskStore
      .getState()
      .refresh()
      .catch((e) => setError(dataTaskErrorMessage(e)));
    const timer = window.setInterval(() => {
      setNow(Date.now());
      const current = useDataTaskStore.getState();
      for (const active of Object.values(current.tasks)) {
        if (!isDataTaskTerminal(active.status))
          void Promise.resolve(getDataTask(active.task_id))
            .then((snapshot) => {
              if (snapshot) current.applySnapshot(snapshot);
            })
            .catch((e) => setError(dataTaskErrorMessage(e)));
      }
    }, 2000);
    return () => window.clearInterval(timer);
  }, [open]);
  useEffect(() => {
    setAccepted([]);
  }, [task?.preview?.plan_id]);
  const invalidate = useCallback(() => {
    const id = useDataTaskStore.getState().selectedTaskId;
    if (id)
      void useDataTaskStore
        .getState()
        .discard(id)
        .catch((e) => setError(dataTaskErrorMessage(e)));
    setAccepted([]);
  }, []);
  const act = async (action: () => Promise<void>) => {
    if (pending) return;
    setPending(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(dataTaskErrorMessage(e));
    } finally {
      setPending(false);
    }
  };
  const invalidated = !!selectedId && invalidatedIds.includes(selectedId);
  const expired =
    !!task?.preview && BigInt(task.preview.expires_at) <= BigInt(now);
  const running =
    !!task && !isDataTaskTerminal(task.status) && task.status !== "ready";
  const Preview =
    task?.request.kind === "transfer" ? DataTransferPreview : DataSyncPreview;
  const percent = task ? dataTaskPercent(task) : null;
  return (
    <WorkspaceDialog
      open={open}
      title={kind === "row_sync" ? "数据同步" : "数据传输"}
      onClose={onClose}
      panelClassName="max-w-[1000px]"
      footer={
        <Button variant="outline" onClick={onClose}>
          关闭面板（任务继续运行）
        </Button>
      }
    >
      <div className="flex flex-col gap-3 text-[length:var(--cs-font-size-base)] leading-6">
        {!!Object.keys(tasks).length && (
          <div className="flex flex-wrap items-center gap-2">
            <OptionSelect
              aria-label="数据任务历史"
              placeholder="选择任务查看进度与结果"
              className="w-[420px] max-w-full"
              // 启动失败的任务没有快照，不作为选中项显示。
              value={task?.task_id ?? ""}
              options={Object.values(tasks)
                .sort((a, b) =>
                  BigInt(a.created_at) > BigInt(b.created_at) ? -1 : 1
                )
                .map((t) => ({
                  value: t.task_id,
                  label: `${t.request.target.database} · ${describeDataTaskProgress(t.status)} · ${t.task_id.slice(0, 8)}`,
                }))}
              onChange={(id) =>
                useDataTaskStore.setState({ selectedTaskId: id })
              }
            />
            <Button
              variant="outline"
              size="compact"
              onClick={() =>
                void act(async () => {
                  if (selectedId)
                    await useDataTaskStore.getState().discard(selectedId);
                  useDataTaskStore.setState({ selectedTaskId: null });
                  setSavedDraft(undefined);
                  setWizardKey((k) => k + 1);
                })
              }
            >
              新建任务
            </Button>
          </div>
        )}
        {!task && (
          <DataTaskWizard
            key={`${wizardContext}:${wizardKey}`}
            kind={draft?.kind ?? kind}
            seed={seed}
            initialDraft={draft}
            onDraftChange={saveDraft}
            onInvalidate={invalidate}
            onStarted={(id) =>
              useDataTaskStore.setState({ selectedTaskId: id })
            }
          />
        )}
        {task && (
          <>
            <strong className="font-semibold">
              {describeDataTaskProgress(task.status)}
            </strong>
            <div>
              已读取 {formatDataCount(task.read_rows)} 行 · 已写入{" "}
              {formatDataCount(task.written_rows)} 行 · 已验证{" "}
              {formatDataCount(task.verified_rows)} 行 ·{" "}
              {formatDataCount(task.bytes)} 字节 ·{" "}
              {formatDataCount(task.elapsed_ms)} 毫秒
            </div>
            {running && (
              <>
                {percent === null ? (
                  <Loader2
                    className="h-5 w-5 animate-spin text-primary"
                    aria-hidden="true"
                  />
                ) : (
                  <Progress label="写入进度" percent={percent} />
                )}
                <Button
                  variant="outline"
                  className="self-start"
                  disabled={
                    pending || ["committing", "cancelling"].includes(task.status)
                  }
                  onClick={() =>
                    void act(() =>
                      useDataTaskStore.getState().cancel(task.task_id)
                    )
                  }
                >
                  {pending || task.status === "cancelling" ? (
                    <Loader2 className="animate-spin" />
                  ) : null}
                  取消任务
                </Button>
              </>
            )}
            {task.preview && task.status === "ready" && (
              <>
                <Preview
                  preview={task.preview}
                  mappings={task.request.mappings}
                  accepted={accepted}
                  onAcceptedChange={setAccepted}
                />
                {invalidated && (
                  <Alert
                    variant="warning"
                    title="保存连接已变更，旧预览已作废，请重新预览"
                  />
                )}
                {expired && (
                  <Alert
                    variant="warning"
                    title="预览已过期，请新建任务重新预览"
                  />
                )}
                <div className="flex gap-2">
                  <Button
                    variant="outline"
                    onClick={() =>
                      void act(async () => {
                        await useDataTaskStore.getState().discard(task.task_id);
                        const { kind, source, target, mappings, mode } =
                          task.request;
                        saveDraft({
                          kind,
                          source,
                          target,
                          mappings,
                          mode,
                          step: 0,
                          mappedEndpoints: endpointsKey(source, target),
                        });
                        setWizardKey((k) => k + 1);
                      })
                    }
                  >
                    修改配置 / 重新预览
                  </Button>
                  <Button
                    variant={
                      ["mirror", "replace"].includes(task.preview.mode)
                        ? "destructive"
                        : "default"
                    }
                    disabled={
                      pending ||
                      expired ||
                      invalidated ||
                      !task.preview.can_execute ||
                      !!task.preview.blockers.length ||
                      requiredPreviewConfirmations(task.preview).some(
                        (id) => !accepted.includes(id)
                      )
                    }
                    onClick={() =>
                      void act(() =>
                        useDataTaskStore.getState().execute(
                          task.task_id,
                          accepted.filter((id) => !id.startsWith("ui:"))
                        )
                      )
                    }
                  >
                    {pending ? <Loader2 className="animate-spin" /> : null}
                    确认执行
                  </Button>
                </div>
              </>
            )}
            {task.result && <DataTaskResult result={task.result} />}
          </>
        )}
        {error && (
          <Alert variant="destructive" title={error}>
            <Button
              variant="outline"
              size="compact-sm"
              className="mt-1"
              onClick={() =>
                void act(() => useDataTaskStore.getState().refresh())
              }
            >
              重新查询任务
            </Button>
          </Alert>
        )}
      </div>
    </WorkspaceDialog>
  );
}
