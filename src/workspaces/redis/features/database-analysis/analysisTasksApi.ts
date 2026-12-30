import { commands } from "../../../../ipc/bindings";
import type { AnalyzeDatabaseInput } from "../../lib/types";
import type {
  AnalysisTaskKey,
  AnalysisTaskResult_Serialize,
  AnalysisTaskScope,
  AnalysisTask_Serialize,
} from "../../../../ipc/bindings";

export type {
  AnalysisTaskScope,
  AnalysisTaskKey,
} from "../../../../ipc/bindings";

export type AnalysisTask = AnalysisTask_Serialize;
export type AnalysisTaskResult = AnalysisTaskResult_Serialize;

export const startAnalysisTask = (input: { analysis: AnalyzeDatabaseInput; database: number; timeout_seconds: number }): Promise<AnalysisTask> => commands.startAnalysisTask(input);
export const listAnalysisTasks = (input: AnalysisTaskScope): Promise<AnalysisTask[]> => commands.listAnalysisTasks(input);
export const getAnalysisTask = (input: AnalysisTaskKey): Promise<AnalysisTaskResult> => commands.getAnalysisTask(input);
export const cancelAnalysisTask = async (input: AnalysisTaskKey): Promise<void> => { await commands.cancelAnalysisTask(input); };
