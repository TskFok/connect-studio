import { commands } from "../../../../ipc/bindings";
import type { DatabaseAnalysisReport } from "../../lib/types";
import type {
  AnalysisHistoryScope,
  AnalysisHistorySummary,
  SavedAnalysis_Serialize,
} from "../../../../ipc/bindings";

export type {
  AnalysisHistoryScope,
  AnalysisHistorySummary,
} from "../../../../ipc/bindings";

export type SavedAnalysis = SavedAnalysis_Serialize;

export const listAnalysisHistory = (input: AnalysisHistoryScope): Promise<AnalysisHistorySummary[]> => commands.listAnalysisHistory(input);
export const saveAnalysisHistory = (input: { connection_id: string; report: DatabaseAnalysisReport }): Promise<AnalysisHistorySummary> => commands.saveAnalysisHistory(input);
export const getAnalysisHistory = (input: AnalysisHistoryScope & { id: string }): Promise<SavedAnalysis> => commands.getAnalysisHistory(input);
export const deleteAnalysisHistory = async (input: AnalysisHistoryScope & { id: string }): Promise<void> => { await commands.deleteAnalysisHistory(input); };
