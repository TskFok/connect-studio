import { useMutation } from "@tanstack/react-query";
import { toast } from "sonner";
import { getSshTunnelForProfile } from "../../lib/connection-security";
import {
  buildConnectionLogContextFromProfile,
  buildRequestLogContext,
} from "../../lib/error-logs";
import {
  extractUnknownErrorDiagnostics,
  extractUnknownErrorMessage,
  getResponseErrorMessage,
} from "../../lib/errors";
import {
  checkRequestAbort,
  isRequestAbort,
} from "../../lib/request-cancellation";
import { executeConsoleRequest } from "../../lib/http-client";
import { parseConsoleRequests } from "../../lib/console-parser";
import { classifyRequestSafety } from "../../lib/request-safety";
import type { ResponseSnapshot } from "../../types/requests";
import type { MutableRefObject } from "react";
import type { AppStateActions } from "../../providers/app-state";
import { RunPayload, buildSuccessfulRequestAudit } from "./helpers";

/**
 * 运行并保存：逐条执行控制台请求（高危请求需确认），成功后保存为请求并记录审计/错误日志。
 */
export function useConsoleRun({
  savedRunContextRef,
  responsePreviewBytes,
  getSshProfileForConnection,
  getPassword,
  getSshSecret,
  flushAppState,
  saveRequestFromDraft,
  recordErrorLog,
  recordAuditLog,
}: {
  savedRunContextRef: MutableRefObject<{ connectionId: string; requestId: string; signal: AbortSignal } | null>;
  responsePreviewBytes: number;
  getSshProfileForConnection: AppStateActions["getSshProfileForConnection"];
  getPassword: AppStateActions["getPassword"];
  getSshSecret: AppStateActions["getSshSecret"];
  flushAppState: AppStateActions["flushAppState"];
  saveRequestFromDraft: AppStateActions["saveRequestFromDraft"];
  recordErrorLog: AppStateActions["recordErrorLog"];
  recordAuditLog: AppStateActions["recordAuditLog"];
}) {
  return useMutation({
    mutationFn: async (payload: RunPayload) => {
      const sshProfile = getSshProfileForConnection(payload.connection);
      const [password, sshSecret] = await Promise.all([getPassword(payload.connection), getSshSecret(sshProfile)]);

      checkRequestAbort(payload.signal);
      if (!password) {
        throw new Error("当前连接未找到已保存密码，请回到连接页重新保存。");
      }

      const requests = parseConsoleRequests(payload.content);
      let lastResponse: ResponseSnapshot | null = null;
      for (const [index, request] of requests.entries()) {
        checkRequestAbort(payload.signal);
        const safety = classifyRequestSafety(request, payload.connection);
        if (safety.blocked) {
          throw new Error(`第 ${index + 1} 条请求被阻断：${safety.reasons.join(" ")}`);
        }
        if (safety.requiresConfirmation) {
          const confirmed = window.confirm(
            `第 ${index + 1} 条请求 ${request.method} ${request.path} 被识别为 ${
              safety.level === "destructive" ? "高危破坏性操作" : "集群管理操作"
            }。\n\n${safety.reasons.join("\n")}\n\n确认继续执行？`,
          );
          if (!confirmed) {
            throw new Error("已取消执行高风险请求。");
          }
        }

        lastResponse = await executeConsoleRequest(payload.connection, { password, sshSecret }, request, getSshTunnelForProfile(sshProfile), {
          responsePreviewBytes,
          signal: payload.signal,
        });
        checkRequestAbort(payload.signal);
        if (!lastResponse.ok) {
          return lastResponse;
        }
      }

      if (!lastResponse) {
        throw new Error("请输入请求内容。");
      }
      return lastResponse;
    },
    async onSuccess(response, payload) {
      if (payload.signal.aborted) return;
      let saveErrorMessage: string | null = null;

      try {
        await flushAppState(() => {
          if (payload.signal.aborted) return;
          const saved = saveRequestFromDraft({
            connectionId: payload.connection.id,
            name: payload.requestName,
            content: payload.content,
            response,
            overwriteRequestId: payload.overwriteRequestId,
          });
          savedRunContextRef.current = { connectionId: payload.connection.id, requestId: saved.id, signal: payload.signal };
        });
      } catch (error) {
        saveErrorMessage = error instanceof Error ? error.message : "保存失败";
      } finally {
        savedRunContextRef.current = null;
      }

      if (payload.signal.aborted) return;
      if (!response.ok) {
        const message = getResponseErrorMessage(response, "请求失败");
        recordErrorLog({
          scope: "request-execution",
          title: "请求执行失败",
          summary: message,
          diagnostics: response.diagnostics,
          status: response.status,
          rawResponse: response.bodyPreview,
          connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
          request: buildRequestLogContext(payload.content),
        });

        if (saveErrorMessage) {
          toast.error(`${message}，且${saveErrorMessage}`);
          return;
        }

        toast.error(`${message}，当前请求已保存。`);
        return;
      }

      const audit = buildSuccessfulRequestAudit(payload.content, payload.connection);
      if (audit) {
        recordAuditLog({
          scope: "request-audit",
          title: audit.title,
          summary: audit.summary,
          diagnostics: audit.diagnostics,
          status: response.status,
          connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
          request: buildRequestLogContext(payload.content),
        });
      }

      if (saveErrorMessage) {
        toast.error(`请求已完成，但${saveErrorMessage}`);
        return;
      }

      toast.success("请求已完成并保存。");
    },
    onError(error, payload) {
      if (payload.signal.aborted || isRequestAbort(error)) return;
      const message = extractUnknownErrorMessage(error, "请求失败");
      toast.error(message);

      recordErrorLog({
        scope: "request-execution",
        title: "请求执行异常",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
        request: buildRequestLogContext(payload.content),
      });
    },
  });
}
