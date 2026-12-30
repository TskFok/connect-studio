/** 数据任务与 Rust 通信的类型；所有计数和时间戳都是十进制字符串。 */
import type {
  DataColumnDiff_Serialize,
  DataDiffItem_Serialize,
  DataDiffPage_Serialize,
  DataEndpoint,
  DataTaskBlocker_Serialize,
  DataTaskCapabilities_Serialize,
  DataTaskPreview_Serialize,
  DataTaskResult_Serialize,
  DataTaskSnapshot_Serialize,
} from "../../../ipc/bindings";

export type {
  DataTaskKind,
  DataTaskMode,
  DataTaskStatus,
  DataEndpoint,
  ColumnMapping,
  TableMapping,
  DataTaskRequest,
  DataTaskError,
  DataTaskObject,
  DataTaskRisk,
  DataTaskCounts,
  DataTablePreview,
  DataValuePreview,
  ExecuteDataTaskInput,
} from "../../../ipc/bindings";

export type DataTaskBlocker = DataTaskBlocker_Serialize;
export type DataTaskCapabilities = DataTaskCapabilities_Serialize;
export type DataTaskPreview = DataTaskPreview_Serialize;
export type DataColumnDiff = DataColumnDiff_Serialize;
export type DataDiffItem = DataDiffItem_Serialize;
export type DataDiffPage = DataDiffPage_Serialize;
export type DataTaskResult = DataTaskResult_Serialize;
export type DataTaskSnapshot = DataTaskSnapshot_Serialize;
export interface DataTaskSeed {
  source?: DataEndpoint;
  tables?: string[];
}
