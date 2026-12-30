import {
  analyzeRequestContentWithAi,
  analyzeRequestContentWithAiStream,
  isAiAnalysisConfigured,
  resolveAiApiKeyForRequest,
} from "./ai-analysis-client";
import { checkRequestAbort, isRequestAbort } from "./request-cancellation";
import type { AiStreamDelta } from "./ai-sse";
import { analyzeRequestContentLocally, type RequestAnalysisResult } from "./request-analyzer";
import type { AiAnalysisSettings } from "../types/ai-settings";

export type AnalyzeRequestOptions = {
  content: string;
  aiSettings: AiAnalysisSettings;
  apiKeyConfigured: boolean;
  preferAi?: boolean;
  signal?: AbortSignal;
  onStreamDelta?: (delta: AiStreamDelta) => void;
};

export async function analyzeRequestContent(options: AnalyzeRequestOptions): Promise<RequestAnalysisResult> {
  checkRequestAbort(options.signal);
  const { content, aiSettings, apiKeyConfigured, preferAi = true, onStreamDelta } = options;

  if (preferAi && isAiAnalysisConfigured(aiSettings, apiKeyConfigured)) {
    try {
      const resolvedApiKey = resolveAiApiKeyForRequest(aiSettings, apiKeyConfigured);
      const request = {
        settings: aiSettings,
        apiKey: resolvedApiKey,
        content,
      };

      if (onStreamDelta) {
        return await analyzeRequestContentWithAiStream(request, onStreamDelta, options.signal);
      }

      return await analyzeRequestContentWithAi(request);
    } catch (error) {
      if (isRequestAbort(error) || options.signal?.aborted) {
        checkRequestAbort(options.signal);
        throw error;
      }
      return analyzeRequestContentLocally(content);
    }
  }

  return analyzeRequestContentLocally(content);
}

export { analyzeRequestContentLocally } from "./request-analyzer";
export type { RequestAnalysisResult, RequestAnalysisSource } from "./request-analyzer";
