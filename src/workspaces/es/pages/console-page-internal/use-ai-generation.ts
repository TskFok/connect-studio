import { useRef, useState } from "react";
import { createAiStreamFrame } from "../../lib/ai-stream-frame";
import {
  checkRequestAbort,
  isRequestAbort,
} from "../../lib/request-cancellation";
import { isAiAnalysisConfigured } from "../../lib/ai-analysis-client";
import { generateRequestContent } from "../../lib/ai-generate-client";
import { getAiCredentialScope } from "../../types/ai-settings";
import type { MutableRefObject } from "react";
import type { AppStateActions, AppStateView } from "../../providers/app-state";
import { useHasOpened } from "./lazy-panels";

type GenerationContext = Parameters<typeof generateRequestContent>[0]["context"];

/** AI 生成请求内容：流式输出与生成结果/错误状态。 */
export function useAiGeneration({
  generateControllerRef,
  aiSettings,
  getAiApiKey,
}: {
  generateControllerRef: MutableRefObject<AbortController | null>;
  aiSettings: AppStateView["aiSettings"];
  getAiApiKey: AppStateActions["getAiApiKey"];
}) {
  const [generateDialogOpen, setGenerateDialogOpen] = useState(false);
  const generateDialogMounted = useHasOpened(generateDialogOpen);
  const [generatedContent, setGeneratedContent] = useState<string | null>(null);
  const [generateError, setGenerateError] = useState<string | null>(null);
  const [generateStreamingReasoning, setGenerateStreamingReasoning] = useState("");
  const [generateStreamingContent, setGenerateStreamingContent] = useState("");
  const [isGenerating, setIsGenerating] = useState(false);
  const closeGeneration = () => {
    generateControllerRef.current?.abort();
    setIsGenerating(false);
    setGenerateDialogOpen(false);
  };
  const generateRequestRef = useRef(0);

  async function runGeneration(description: string, context: GenerationContext) {
    if (isGenerating) {
      return;
    }

    generateControllerRef.current?.abort();
    const controller = new AbortController();
    generateControllerRef.current = controller;
    const streamFrame = createAiStreamFrame(controller.signal,
      (text) => setGenerateStreamingReasoning(current => current + text),
      (text) => setGenerateStreamingContent(current => current + text),
    );
    const requestId = generateRequestRef.current + 1;
    generateRequestRef.current = requestId;
    setIsGenerating(true);
    setGeneratedContent(null);
    setGenerateError(null);
    setGenerateStreamingReasoning("");
    setGenerateStreamingContent("");

    try {
      const apiKey = await getAiApiKey(getAiCredentialScope(aiSettings));
      checkRequestAbort(controller.signal);
      const useAiStream = isAiAnalysisConfigured(aiSettings, apiKey);
      const content = await generateRequestContent({
        description,
        aiSettings,
        apiKey,
        context,
        signal: controller.signal,
        onStreamDelta: useAiStream ? streamFrame.push : undefined,
      });

      if (controller.signal.aborted || generateRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      setGeneratedContent(content);
      setGenerateStreamingReasoning("");
      setGenerateStreamingContent("");
    } catch (error) {
      if (isRequestAbort(error) || controller.signal.aborted || generateRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      const message = error instanceof Error ? error.message : "AI 生成失败";
      setGenerateError(message);
      setGenerateStreamingReasoning("");
      setGenerateStreamingContent("");
    } finally {
      streamFrame.finish();
      if (!controller.signal.aborted && generateRequestRef.current === requestId) {
        setIsGenerating(false);
      }
    }
  }

  function handleOpenGenerateDialog() {
    setGeneratedContent(null);
    setGenerateError(null);
    setGenerateStreamingReasoning("");
    setGenerateStreamingContent("");
    setGenerateDialogOpen(true);
  }

  return {
    generateDialogOpen,
    setGenerateDialogOpen,
    generateDialogMounted,
    generatedContent,
    generateError,
    generateStreamingReasoning,
    generateStreamingContent,
    isGenerating,
    setIsGenerating,
    closeGeneration,
    runGeneration,
    handleOpenGenerateDialog,
  };
}
