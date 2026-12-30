import { useRef, useState } from "react";
import { toast } from "sonner";
import { createAiStreamFrame } from "../../lib/ai-stream-frame";
import { isRequestAbort } from "../../lib/request-cancellation";
import {
  analyzeRequestContent,
  type RequestAnalysisResult,
} from "../../lib/request-analysis";
import { isAiAnalysisConfigured } from "../../lib/ai-analysis-client";
import type { MutableRefObject } from "react";
import type { AppStateActions, AppStateView } from "../../providers/app-state";
import { useHasOpened } from "./lazy-panels";

/** AI 请求分析：流式输出、结果/错误状态与分析历史选择。 */
export function useAiAnalysis({
  analysisControllerRef,
  aiSettings,
  currentConnection,
  aiApiKeyConfigured,
  recordAiAnalysisHistory,
}: {
  analysisControllerRef: MutableRefObject<AbortController | null>;
  aiSettings: AppStateView["aiSettings"];
  currentConnection: AppStateView["currentConnection"];
  aiApiKeyConfigured: boolean;
  recordAiAnalysisHistory: AppStateActions["recordAiAnalysisHistory"];
}) {
  const [analysisDialogOpen, setAnalysisDialogOpen] = useState(false);
  const [analysisResult, setAnalysisResult] = useState<RequestAnalysisResult | null>(null);
  const [analysisError, setAnalysisError] = useState<string | null>(null);
  const [analysisStreamingReasoning, setAnalysisStreamingReasoning] = useState("");
  const [analysisStreamingContent, setAnalysisStreamingContent] = useState("");
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  const [selectedHistoryId, setSelectedHistoryId] = useState<string | null>(null);
  const analysisDialogMounted = useHasOpened(analysisDialogOpen);
  const closeAnalysis = () => {
    analysisControllerRef.current?.abort();
    setIsAnalyzing(false);
    setAnalysisDialogOpen(false);
  };
  const analysisRequestRef = useRef(0);

  async function runAnalysis(content: string) {
    if (isAnalyzing) {
      return;
    }

    analysisControllerRef.current?.abort();
    const controller = new AbortController();
    analysisControllerRef.current = controller;
    const streamFrame = createAiStreamFrame(controller.signal,
      (text) => setAnalysisStreamingReasoning(current => current + text),
      (text) => setAnalysisStreamingContent(current => current + text),
    );
    const requestId = analysisRequestRef.current + 1;
    analysisRequestRef.current = requestId;
    setIsAnalyzing(true);
    setAnalysisResult(null);
    setAnalysisError(null);
    setAnalysisStreamingReasoning("");
    setAnalysisStreamingContent("");
    setSelectedHistoryId(null);
    setAnalysisDialogOpen(true);

    try {
      const useAiStream = isAiAnalysisConfigured(aiSettings, aiApiKeyConfigured);
      const result = await analyzeRequestContent({
        content,
        aiSettings,
        apiKeyConfigured: aiApiKeyConfigured,
        signal: controller.signal,
        onStreamDelta: useAiStream ? streamFrame.push : undefined,
      });

      if (controller.signal.aborted || analysisRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      setAnalysisResult(result);
      setAnalysisStreamingReasoning("");
      setAnalysisStreamingContent("");

      if (result.source === "ai") {
        recordAiAnalysisHistory({
          connectionId: currentConnection?.id ?? null,
          connectionName: currentConnection?.name ?? null,
          requestContent: content,
          result,
        });
      } else if (aiSettings.enabled && isAiAnalysisConfigured(aiSettings, aiApiKeyConfigured)) {
        toast.message("AI 分析失败，已回退到本地规则分析。");
      }
    } catch (error) {
      if (isRequestAbort(error) || controller.signal.aborted || analysisRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      const message = error instanceof Error ? error.message : "AI 分析失败";
      setAnalysisError(message);
      setAnalysisStreamingReasoning("");
      setAnalysisStreamingContent("");
    } finally {
      streamFrame.finish();
      if (!controller.signal.aborted && analysisRequestRef.current === requestId) {
        setIsAnalyzing(false);
      }
    }
  }

  return {
    analysisDialogOpen,
    setAnalysisDialogOpen,
    analysisDialogMounted,
    analysisResult,
    analysisError,
    analysisStreamingReasoning,
    analysisStreamingContent,
    isAnalyzing,
    setIsAnalyzing,
    selectedHistoryId,
    setSelectedHistoryId,
    closeAnalysis,
    runAnalysis,
  };
}
