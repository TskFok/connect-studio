/**
 * Redis 工作台使用的类型。
 *
 * 与 Rust 通信的类型一律来自生成的绑定：后端返回的数据用 `_Serialize` 形态，
 * 提交给后端的数据用 `_Deserialize` 形态。绑定不能直接使用时在此派生并注明原因，
 * 不要重新手写字段。
 */
import type {
  AcknowledgeStreamPendingEntriesInput as AcknowledgeStreamPendingEntriesInputIpc,
  AddVectorSetElementsInput_Deserialize,
  AggregateArrayInput_Deserialize,
  AppendArrayInput as AppendArrayInputIpc,
  AppendJsonArrayInput as AppendJsonArrayInputIpc,
  AppError_Serialize,
  ArrayKeyInput as ArrayKeyInputIpc,
  ArrayMultiGetInput as ArrayMultiGetInputIpc,
  ArrayRangeInput as ArrayRangeInputIpc,
  ArrayScanInput_Deserialize,
  ArraySummary as ArraySummaryIpc,
  ClaimStreamPendingEntriesInput as ClaimStreamPendingEntriesInputIpc,
  CreateArrayInput_Deserialize,
  CreateKeyInput_Deserialize,
  CreateStreamConsumerGroupInput as CreateStreamConsumerGroupInputIpc,
  CreateVectorSetInput_Deserialize,
  DeleteArrayElementsInput as DeleteArrayElementsInputIpc,
  DeleteArrayRangeInput as DeleteArrayRangeInputIpc,
  DeleteKeyInput as DeleteKeyInputIpc,
  DeleteKeysInput as DeleteKeysInputIpc,
  DeleteStreamConsumerGroupInput as DeleteStreamConsumerGroupInputIpc,
  DeleteStreamConsumerInput as DeleteStreamConsumerInputIpc,
  DeleteVectorSetElementsInput as DeleteVectorSetElementsInputIpc,
  ExportKeysInput as ExportKeysInputIpc,
  GetJsonPathInput,
  GetKeyInput as GetKeyInputIpc,
  GetKeySearchIndexesInput as GetKeySearchIndexesInputIpc,
  GetStreamConsumerGroupsInput as GetStreamConsumerGroupsInputIpc,
  GetStreamConsumersInput as GetStreamConsumersInputIpc,
  GetStreamPendingEntriesInput_Deserialize,
  JsonMutationResult_Serialize,
  JsonPathValue_Serialize,
  KeyInfoInput as KeyInfoInputIpc,
  KeyInfo_Serialize,
  KeySummary_Serialize,
  KeyValue_Serialize,
  ListVectorSetElementsInput_Deserialize,
  RedisAppSettings,
  RedisValue_Deserialize,
  RedisValue_Serialize,
  RenameKeyInput as RenameKeyInputIpc,
  ScanPage_Serialize,
  SearchArrayInput_Deserialize,
  SearchKeyResult_Serialize,
  SearchQueryResult_Serialize,
  SearchVectorQueryInput as SearchVectorQueryInputIpc,
  SearchVectorQueryResult as SearchVectorQueryResultIpc,
  SetArrayElementInput as SetArrayElementInputIpc,
  SetJsonPathInput as SetJsonPathInputIpc,
  SetKeyInput_Deserialize,
  SetKeyTtlInput as SetKeyTtlInputIpc,
  SetVectorSetAttributesInput as SetVectorSetAttributesInputIpc,
  VectorSetElementInput as VectorSetElementInputIpc,
  VectorSetElementPayload_Deserialize,
  VectorSetKeyInput as VectorSetKeyInputIpc,
  VectorSetSummary_Serialize,
  VectorSimilarityQueryInput_Deserialize,
} from "../../../ipc/bindings";
import type { Narrow } from "../../../ipc/narrow";
import type { BrowserInput, BrowserKey, BrowserKeyList } from "./binaryIpc";

// ==================== 后端返回 ====================

export type {
  AnalysisKey_Serialize as AnalysisKey,
  ArrayAggregateResult,
  ArrayCell_Serialize as ArrayCell,
  ArrayMutationResult_Serialize as ArrayMutationResult,
  ArrayRange_Serialize as ArrayRange,
  ArrayScan_Serialize as ArrayScan,
  ArraySearchResult,
  ClusterNodeMetrics_Serialize as ClusterNodeMetrics,
  ClusterTopology_Serialize as ClusterTopology,
  CommandDefinition,
  CommandExecutionItem_Serialize as CommandExecutionItem,
  CommandHistoryEntry_Serialize as CommandHistoryEntry,
  CommandResult,
  ConnectionProfile_Serialize as ConnectionProfile,
  ConnectionSummary_Serialize as TerminalSshHostSummary,
  DatabaseAnalysisReport_Serialize as DatabaseAnalysisReport,
  DatabaseOverview_Serialize as DatabaseOverview,
  ExpirationGroup,
  InstanceDetails_Serialize as InstanceDetails,
  InstanceOverview_Serialize as InstanceOverview,
  KeySearchIndexSummary,
  ListSearchIndexesResult,
  ModuleCapabilities_Serialize as ModuleCapabilities,
  NamespaceSummary,
  ProfilerSession,
  PubSubSession,
  QueryLibraryItem,
  RedisConnectionInfo_Serialize as ConnectionInfo,
  SearchIndexAttribute_Serialize as SearchIndexAttribute,
  SearchIndexInfo_Serialize as SearchIndexInfo,
  SearchIndexSummary,
  SlowLogConfig,
  SlowLogEntry_Serialize as SlowLogEntry,
  SshHostKeyChallenge,
  StreamConsumer,
  StreamConsumerGroup,
  StreamEntry,
  StreamPendingEntry,
  TypeSummary,
  Value as JsonValue,
  VectorSetElement_Serialize as VectorSetElement,
  VectorSetPage_Serialize as VectorSetPage,
  VectorSimilarityResult_Serialize as VectorSimilarityResult,
} from "../../../ipc/bindings";

/** 后端用 `emit` 推送的事件；在 src-tauri/src/lib.rs 的 `ipc_builder` 中登记后进入绑定。 */
export type {
  ProfilerEvent,
  ProfilerStatusEvent_Serialize as ProfilerStatusEvent,
  PubSubMessageEvent_Serialize as PubSubMessageEvent,
  PubSubStatusEvent_Serialize as PubSubStatusEvent,
} from "../../../ipc/bindings";

// ==================== 提交给后端 ====================

export type {
  AnalyzeDatabaseInput,
  ArrayAggregateOperation,
  ClearCommandHistoryInput,
  ClusterConfig_Deserialize as ClusterConfig,
  ConnectionEndpoint,
  CreateSearchIndexInput_Deserialize as CreateSearchIndexInput,
  DeleteCommandHistoryInput,
  ExecuteCommandInput,
  ExecuteCommandsInput,
  GetSlowLogsInput,
  ImportKeysInput_Deserialize as ImportKeysInput,
  PublishPubSubInput,
  PubSubTopic,
  QueryLibraryItemInput_Deserialize as QueryLibraryItemInput,
  RedisSshAuthMethod as SshAuthMethod,
  RedisSshConfig_Deserialize as SshConfig,
  SaveCommandHistoryInput_Deserialize as SaveCommandHistoryInput,
  SaveConnectionInput_Deserialize as SaveConnectionInput,
  ScanAllKeysInput_Deserialize as ScanAllKeysInput,
  ScanKeysInput_Deserialize as ScanKeysInput,
  SearchFieldType,
  SearchIndexInput,
  SearchKeyType,
  SearchQueryInput_Deserialize as SearchQueryInput,
  SearchVectorConfig_Deserialize as SearchVectorConfig,
  SelectDatabaseInput,
  SentinelConfig_Deserialize as SentinelConfig,
  StartProfilerInput,
  StartPubSubInput,
  StopProfilerInput,
  StopPubSubInput,
  UpdateSlowLogConfigInput_Deserialize as UpdateSlowLogConfigInput,
} from "../../../ipc/bindings";

// ==================== Redis 键：字节与浏览器键 ====================
//
// Rust 以 RedisBytes 收发键；界面状态需要可比较的标识，因此使用浏览器键字符串。
// 两者只在 binaryIpc.ts 中转换，这里的类型与该处的转换位置对应。

export type ArraySummary = BrowserKey<ArraySummaryIpc>;
export type JsonMutationResult = BrowserKey<JsonMutationResult_Serialize>;
export type JsonPathValue = BrowserKey<JsonPathValue_Serialize>;
export type KeyInfo = BrowserKey<KeyInfo_Serialize>;
export type KeySummary = BrowserKey<KeySummary_Serialize>;
export type ScanPage = BrowserKeyList<ScanPage_Serialize, "keys">;
export type SearchKeyResult = BrowserKey<SearchKeyResult_Serialize>;
export type SearchQueryResult = BrowserKeyList<SearchQueryResult_Serialize, "keys">;
export type SearchVectorQueryResult = BrowserKeyList<SearchVectorQueryResultIpc, "matches">;
export type VectorSetSummary = BrowserKey<VectorSetSummary_Serialize>;

export type AcknowledgeStreamPendingEntriesInput = BrowserInput<AcknowledgeStreamPendingEntriesInputIpc>;
export type AggregateArrayInput = BrowserInput<AggregateArrayInput_Deserialize>;
export type AppendArrayInput = BrowserInput<AppendArrayInputIpc>;
export type AppendJsonArrayInput = BrowserInput<AppendJsonArrayInputIpc>;
export type ArrayKeyInput = BrowserInput<ArrayKeyInputIpc>;
export type ArrayMultiGetInput = BrowserInput<ArrayMultiGetInputIpc>;
export type ArrayRangeInput = BrowserInput<ArrayRangeInputIpc>;
export type ArrayScanInput = BrowserInput<ArrayScanInput_Deserialize>;
export type ClaimStreamPendingEntriesInput = BrowserInput<ClaimStreamPendingEntriesInputIpc>;
export type CreateArrayInput = BrowserInput<CreateArrayInput_Deserialize>;
export type CreateKeyInput = BrowserInput<CreateKeyInput_Deserialize>;
export type CreateStreamConsumerGroupInput = BrowserInput<CreateStreamConsumerGroupInputIpc>;
export type DeleteArrayElementsInput = BrowserInput<DeleteArrayElementsInputIpc>;
export type DeleteArrayRangeInput = BrowserInput<DeleteArrayRangeInputIpc>;
export type DeleteKeyInput = BrowserInput<DeleteKeyInputIpc>;
export type DeleteKeysInput = BrowserInput<DeleteKeysInputIpc>;
export type DeleteStreamConsumerGroupInput = BrowserInput<DeleteStreamConsumerGroupInputIpc>;
export type DeleteStreamConsumerInput = BrowserInput<DeleteStreamConsumerInputIpc>;
export type DeleteVectorSetElementsInput = BrowserInput<DeleteVectorSetElementsInputIpc>;
export type ExportKeysInput = BrowserInput<ExportKeysInputIpc>;
export type GetKeyInput = BrowserInput<GetKeyInputIpc>;
export type GetKeySearchIndexesInput = BrowserInput<GetKeySearchIndexesInputIpc>;
export type GetStreamConsumerGroupsInput = BrowserInput<GetStreamConsumerGroupsInputIpc>;
export type GetStreamConsumersInput = BrowserInput<GetStreamConsumersInputIpc>;
export type GetStreamPendingEntriesInput = BrowserInput<GetStreamPendingEntriesInput_Deserialize>;
/** 读取与删除共用；两者在 Rust 中字段相同。 */
export type JsonPathInput = BrowserInput<GetJsonPathInput>;
export type KeyInfoInput = BrowserInput<KeyInfoInputIpc>;
export type ListVectorSetElementsInput = BrowserInput<ListVectorSetElementsInput_Deserialize>;
export type RenameKeyInput = BrowserInput<RenameKeyInputIpc>;
export type SearchArrayInput = BrowserInput<SearchArrayInput_Deserialize>;
export type SetArrayElementInput = BrowserInput<SetArrayElementInputIpc>;
export type SetJsonPathInput = BrowserInput<SetJsonPathInputIpc>;
export type SetKeyInput = BrowserInput<SetKeyInput_Deserialize>;
export type SetKeyTtlInput = BrowserInput<SetKeyTtlInputIpc>;
export type SetVectorSetAttributesInput = BrowserInput<SetVectorSetAttributesInputIpc>;
export type VectorSetElementInput = BrowserInput<VectorSetElementInputIpc>;
export type VectorSetKeyInput = BrowserInput<VectorSetKeyInputIpc>;

/** 导出文件的内容，键保持 RedisBytes，不转换为浏览器键。 */
export type { ExportedKey_Deserialize as ExportedKey } from "../../../ipc/bindings";

// ==================== 键的值 ====================

/**
 * 绑定为枚举的每个分支补上其余分支的 `?: undefined`，`"String" in value` 因此无法收窄类型。
 * 这里去掉这些字段，恢复成实际 JSON 的形状：只含一个分支名。
 */
type ExternallyTagged<T> = T extends unknown
  ? { [K in keyof T as T[K] extends undefined ? never : K]: T[K] }
  : never;

export type RedisValue = ExternallyTagged<RedisValue_Deserialize>;
export type KeyValue = Narrow<
  BrowserKey<KeyValue_Serialize>,
  { value: ExternallyTagged<RedisValue_Serialize> }
>;

// ==================== 向量输入 ====================
//
// 绑定把 f64 写成 `number | null`，因为 NaN 与无穷大会序列化为 null；
// 但 Rust 读取时拒绝 null，所以提交的向量分量只能是数字。

export type SearchVectorQueryInput = Narrow<SearchVectorQueryInputIpc, { vector: number[] }>;
export type VectorSetElementPayload = Narrow<
  VectorSetElementPayload_Deserialize,
  { vector_values?: number[] | null }
>;
export type CreateVectorSetInput = Narrow<
  BrowserInput<CreateVectorSetInput_Deserialize>,
  { elements: VectorSetElementPayload[] }
>;
export type AddVectorSetElementsInput = Narrow<
  BrowserInput<AddVectorSetElementsInput_Deserialize>,
  { elements: VectorSetElementPayload[] }
>;
export type VectorSimilarityQueryInput = Narrow<
  BrowserInput<VectorSimilarityQueryInput_Deserialize>,
  { by_vector?: number[] | null }
>;

// ==================== 应用设置与错误 ====================

export type CommandDisplayFormat = "raw" | "text" | "json";

/** Rust 以 String 保存这两项，读写时校验为下列取值，绑定因此只有 string。 */
export type AppSettings = Narrow<
  RedisAppSettings,
  { theme: "system" | "light" | "dark"; result_format: CommandDisplayFormat }
>;

/**
 * `call()` 归一化后的错误：去掉值为 null 的可选字段，只保留有内容的字符串。
 *
 * `code` 不限于 Rust 的错误码，前端在无法识别错误时使用 `IPC_ERROR`；
 * 需要按错误码处理时使用 `hasErrorCode`。
 */
export type IpcError = {
  [K in keyof AppError_Serialize]: K extends "code" ? string : Exclude<AppError_Serialize[K], null>;
};

// ==================== 只属于前端的类型 ====================

/** 界面导航的页面。 */
export type Workspace =
  | "browser"
  | "search-query"
  | "workbench"
  | "cli"
  | "database"
  | "database-analysis"
  | "observability"
  | "topology"
  | "query-library"
  | "settings";

/** 工作台的结果显示方式；tree 与 table 只在界面使用，不写入应用设置。 */
export type WorkbenchResultFormat = CommandDisplayFormat | "tree" | "table";
