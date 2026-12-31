import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useTransientFeedback } from "../../components/useTransientFeedback";

import type {
  WorkbenchResultFormat,
  CommandExecutionItem,
  CommandResult as CommandResultValue,
  IpcError,
} from "../../lib/types";
import { RespTable, RespTree } from "./RespResult";
import BuiltinVisualization from "./BuiltinVisualization";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { OptionSelect } from "@/components/ui/option-select";
import { cn } from "@/lib/utils";
import { codeBlockClass, dangerNoticeClass, emptyTextClass, eyebrowClass, panelClass, panelHeadingClass, tagClass } from "../../components/classNames";

interface CommandResultProps {
  command?: string;
  result: CommandResultValue | null;
  error: IpcError | null;
  batchResults?: CommandExecutionItem[];
  format?: WorkbenchResultFormat;
  onFormatChange?: (format: WorkbenchResultFormat) => void;
}

export function formatResult(value: unknown, format: WorkbenchResultFormat = "text"): string {
  if (typeof value === "string") {
    return format === "json" ? JSON.stringify(value, null, 2) : value;
  }
  if (value === null) {
    return "null";
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }

  try {
    return JSON.stringify(value, null, format === "raw" ? 0 : 2) ?? "undefined";
  } catch {
    return "无法显示结果。";
  }
}

export function CommandResult({
  command = "",
  result,
  error,
  batchResults = [],
  format = "text",
  onFormatChange,
}: CommandResultProps) {
  const [copyStatus, setCopyStatus, copyStatusToken] = useTransientFeedback();
  const [copyFailed, setCopyFailed, copyFailedToken] = useFeedbackState(false);
  const formattedResult = result ? formatResult(result.value, format) : null;
  const isLargeResult = Boolean(formattedResult && formattedResult.length > 2000);
  const hasBatchResults = batchResults.length > 0;
  const copyValue = hasBatchResults
    ? batchResults
        .map((item) =>
          item.result
            ? `${item.command}\n${formatResult(item.result.value, format)}`
            : `${item.command}\n错误：${item.error_code ?? "COMMAND_FAILED"}`,
        )
        .join("\n\n")
    : formattedResult;

  const handleCopy = async () => {
    if (!copyValue) {
      return;
    }
    try {
      await navigator.clipboard.writeText(copyValue);
      setCopyFailed(false);
      setCopyStatus("已复制");
    } catch {
      setCopyStatus(null);
      setCopyFailed(true);
    }
  };

  return (
    <section
      className={cn(panelClass, "relative flex min-h-0 flex-col overflow-auto overscroll-contain [&>*]:shrink-0")}
      role="group"
      aria-label="命令结果"
      aria-live="polite"
    >
      <div className={cn(panelHeadingClass, "flex-wrap")}>
        <div>
          <p className={eyebrowClass}>RESULT</p>
          <h2>命令结果</h2>
        </div>
        <div className="flex items-end justify-end gap-2">
          {result || hasBatchResults ? (
            <FormField label="结果格式" className="min-w-[92px]">
              {(control) => (
                <OptionSelect
                  {...control}
                  aria-label="结果格式"
                  value={format}
                  onChange={(value) => onFormatChange?.(value as WorkbenchResultFormat)}
                  options={[
                    { value: "raw", label: "Raw" },
                    { value: "text", label: "Text" },
                    { value: "json", label: "JSON" },
                    { value: "tree", label: "树形" },
                    { value: "table", label: "表格" },
                  ]}
                />
              )}
            </FormField>
          ) : null}
          {result || hasBatchResults ? (
            <Button variant="ghost" size="compact" onClick={() => void handleCopy()}>
              复制结果
            </Button>
          ) : null}
          {result ? <span className={cn(tagClass, "uppercase")}>{result.kind}</span> : null}
        </div>
      </div>

      {error ? (
        <div role="alert" className={dangerNoticeClass}>
          <strong>{error.code}</strong>
          <span>{error.message}</span>
        </div>
      ) : hasBatchResults ? (
        <ol className="mb-0 mt-4 grid list-none gap-2.5 px-1 [&>li]:rounded-sm [&>li]:border [&>li]:border-border [&>li]:bg-surface-subtle [&>li]:p-2.5 [&_pre]:mt-2" aria-label="批量命令结果">
          {batchResults.map((item, index) => (
            <li key={`${item.command}-${index}`}>
              <div className="flex items-center justify-between gap-2.5 text-[11px] text-muted-foreground [&>code]:overflow-hidden [&>code]:whitespace-pre-wrap">
                <code>{item.command}</code>
                <span>{item.error_code ? `错误：${item.error_code}` : "成功"}</span>
              </div>
              {item.result ? <BuiltinVisualization key={`${item.command}-${JSON.stringify(item.result.value)}`} command={item.command} value={item.result.value} /> : null}
              {item.result ? (
                format === "tree" ? <RespTree key={JSON.stringify(item.result.value)} value={item.result.value} /> : format === "table" ? <RespTable key={JSON.stringify(item.result.value)} value={item.result.value} /> : <pre className={cn(codeBlockClass, "text-[var(--status-success-text)]")}>
                  {formatResult(item.result.value, format)}
                </pre>
              ) : null}
            </li>
          ))}
        </ol>
      ) : result && formattedResult !== null ? (
        <>
        <BuiltinVisualization key={`${command}-${formattedResult}`} command={command} value={result.value} />
        {
        format === "tree" ? <RespTree key={formattedResult} value={result.value} /> : format === "table" ? <RespTable key={formattedResult} value={result.value} /> :
        <details className="mt-4 border-t border-border" open={!isLargeResult}>
          <summary className="min-h-10 cursor-pointer py-2.5 text-xs font-medium text-primary">
            {isLargeResult ? "查看完整结果" : "返回值"}
          </summary>
          <pre className={cn(codeBlockClass, "text-[var(--status-success-text)]")}>{formattedResult}</pre>
        </details>
        }
        </>
      ) : (
        <p className={emptyTextClass}>执行命令后，Redis 返回值会显示在这里。</p>
      )}
      {copyStatus ? <Toast kind="success" message={copyStatus} resetKey={copyStatusToken} onClose={() => setCopyStatus(null)} /> : null}
      {copyFailed ? <Toast kind="error" message="复制失败，请手动复制结果。" resetKey={copyFailedToken} onClose={() => setCopyFailed(false)} /> : null}
    </section>
  );
}

export default CommandResult;
