import { commands } from "../../../../ipc/bindings";
import type { DatabaseAnalysisReport } from "../../lib/types";

export interface AnalysisHistoryScope { connection_id: string; database: number }
export interface AnalysisHistorySummary {
  id: string; saved_at: number; database: number; pattern: string;
  total_keys: number; total_memory: number; truncated: boolean;
}
export interface SavedAnalysis {
  id: string; connection_id: string; saved_at: number; report: DatabaseAnalysisReport;
}
export const listAnalysisHistory = (input: AnalysisHistoryScope): Promise<AnalysisHistorySummary[]> => commands.listAnalysisHistory(input);
export const saveAnalysisHistory = (input: { connection_id: string; report: DatabaseAnalysisReport }): Promise<AnalysisHistorySummary> => commands.saveAnalysisHistory(input);
export const getAnalysisHistory = (input: AnalysisHistoryScope & { id: string }): Promise<SavedAnalysis> => commands.getAnalysisHistory(input);
export const deleteAnalysisHistory = async (input: AnalysisHistoryScope & { id: string }): Promise<void> => { await commands.deleteAnalysisHistory(input); };
