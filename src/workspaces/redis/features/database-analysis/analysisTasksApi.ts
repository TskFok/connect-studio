import { commands } from "../../../../ipc/bindings";
import type { AnalyzeDatabaseInput, DatabaseAnalysisReport } from "../../lib/types";

export interface AnalysisTask {
  id: string;
  connection_id: string;
  database: number;
  analysis: AnalyzeDatabaseInput;
  status: "running" | "completed" | "partial_failure" | "cancelled" | "timed_out" | "failed";
  progress: DatabaseAnalysisReport["progress"];
  nodes_total: number;
  nodes_completed: number;
  error_code: string | null;
  started_at: number;
  cancel_requested: boolean;
}
export interface AnalysisTaskScope { connection_id: string; database: number }
export interface AnalysisTaskKey extends AnalysisTaskScope { task_id: string }
export interface AnalysisTaskResult { task: AnalysisTask; report: DatabaseAnalysisReport | null }
export const startAnalysisTask = (input: { analysis: AnalyzeDatabaseInput; database: number; timeout_seconds: number }): Promise<AnalysisTask> => commands.startAnalysisTask(input);
export const listAnalysisTasks = (input: AnalysisTaskScope): Promise<AnalysisTask[]> => commands.listAnalysisTasks(input);
export const getAnalysisTask = (input: AnalysisTaskKey): Promise<AnalysisTaskResult> => commands.getAnalysisTask(input);
export const cancelAnalysisTask = async (input: AnalysisTaskKey): Promise<void> => { await commands.cancelAnalysisTask(input); };
