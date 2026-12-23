import { isTauri } from "@tauri-apps/api/core";
import { redisCommands } from "./binaryIpc";

import type {
  AggregateArrayInput,
  AppendArrayInput,
  ArrayKeyInput,
  ArrayMultiGetInput,
  ArrayMutationResult,
  ArrayRange,
  ArrayRangeInput,
  ArrayScan,
  ArrayScanInput,
  ArraySearchResult,
  ArraySummary,
  CreateArrayInput,
  AppendJsonArrayInput,
  CommandDefinition,
  CommandExecutionItem,
  CommandHistoryEntry,
  CommandResult,
  AcknowledgeStreamPendingEntriesInput,
  AnalyzeDatabaseInput,
  AppSettings,
  ConnectionInfo,
  ClusterTopology,
  ConnectionProfile,
  CreateSearchIndexInput,
  CreateKeyInput,
  CreateStreamConsumerGroupInput,
  DatabaseOverview,
  DatabaseAnalysisReport,
  DeleteKeysInput,
  DeleteKeyInput,
  DeleteArrayElementsInput,
  DeleteArrayRangeInput,
  DeleteStreamConsumerGroupInput,
  DeleteStreamConsumerInput,
  ExecuteCommandsInput,
  ExecuteCommandInput,
  ExportedKey,
  ExportKeysInput,
  GetSlowLogsInput,
  GetKeyInput,
  GetKeySearchIndexesInput,
  JsonMutationResult,
  JsonPathInput,
  JsonPathValue,
  GetStreamConsumerGroupsInput,
  GetStreamConsumersInput,
  GetStreamPendingEntriesInput,
  IpcError,
  ImportKeysInput,
  InstanceOverview,
  InstanceDetails,
  KeyInfo,
  KeyInfoInput,
  KeySummary,
  KeyValue,
  ModuleCapabilities,
  ListSearchIndexesResult,
  KeySearchIndexSummary,
  SearchIndexInfo,
  SearchIndexInput,
  SearchQueryInput,
  SearchQueryResult,
  SearchArrayInput,
  RenameKeyInput,
  SaveConnectionInput,
  SshHostKeyChallenge,
  SaveCommandHistoryInput,
  AddVectorSetElementsInput,
  CreateVectorSetInput,
  DeleteVectorSetElementsInput,
  VectorSetElement,
  VectorSetElementInput,
  VectorSetKeyInput,
  VectorSetPage,
  VectorSetSummary,
  VectorSimilarityQueryInput,
  VectorSimilarityResult,
  SetVectorSetAttributesInput,
  QueryLibraryItem,
  QueryLibraryItemInput,
  PublishPubSubInput,
  PubSubSession,
  ProfilerSession,
  ScanAllKeysInput,
  ScanKeysInput,
  ScanPage,
  SelectDatabaseInput,
  SetJsonPathInput,
  SetKeyInput,
  SetKeyTtlInput,
  SetArrayElementInput,
  SlowLogConfig,
  SlowLogEntry,
  StartPubSubInput,
  StartProfilerInput,
  StopProfilerInput,
  StopPubSubInput,
  StreamConsumer,
  StreamConsumerGroup,
  StreamPendingEntry,
  TerminalSshHostSummary,
  UpdateSlowLogConfigInput,
} from "./types";

function isBrowserPreview(): boolean {
  return (
    typeof window !== "undefined" &&
    import.meta.env.MODE !== "test" &&
    !isTauri()
  );
}

const IPC_ERROR: IpcError = {
  code: "IPC_ERROR",
  message: "IPC 调用失败",
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function normalizeError(error: unknown): IpcError {
  if (
    isRecord(error) &&
    typeof error.code === "string" &&
    typeof error.message === "string"
  ) {
    return {
      code: error.code,
      message: error.message,
      ...(typeof error.diagnostics === "string" && error.diagnostics.trim()
        ? { diagnostics: error.diagnostics.trim() }
        : {}),
      ...(error.code === "SSH_HOST_KEY_UNKNOWN" && typeof error.challenge_id === "string" &&
        /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(error.challenge_id)
        ? { challenge_id: error.challenge_id }
        : {}),
    };
  }

  return { ...IPC_ERROR };
}

async function call<T>(request: Promise<T>): Promise<T> {
  try {
    return await request;
  } catch (error) {
    throw normalizeError(error);
  }
}

export function listConnections(): Promise<ConnectionProfile[]> {
  if (isBrowserPreview()) return Promise.resolve([]);
  return call(redisCommands.listConnections());
}

export function listTerminalSshHosts(): Promise<TerminalSshHostSummary[]> {
  if (isBrowserPreview()) return Promise.resolve([]);
  // 终端命令以字符串说明失败原因，不经 call() 归一化，否则原因会被替换为通用 IPC 错误。
  return redisCommands.listConnectionSummaries();
}

export function saveConnection(
  input: SaveConnectionInput,
): Promise<ConnectionProfile> {
  return call(redisCommands.saveConnection(input));
}

export async function deleteConnection(connectionId: string): Promise<void> {
  await call(redisCommands.redisDeleteConnection(connectionId));
}

export function testConnection(input: SaveConnectionInput): Promise<ConnectionInfo> {
  return call(redisCommands.redisTestConnection(input));
}

export function openConnection(connectionId: string): Promise<ConnectionInfo> {
  return call(redisCommands.openConnection(connectionId));
}

export function getSshHostKeyChallenge(challengeId: string): Promise<SshHostKeyChallenge> {
  return call(redisCommands.getSshHostKeyChallenge(challengeId));
}

export async function trustSshHostKey(challengeId: string): Promise<void> {
  await call(redisCommands.trustSshHostKey(challengeId));
}

export async function discardSshHostKey(challengeId: string): Promise<void> {
  await call(redisCommands.discardSshHostKey(challengeId));
}

export async function clearSshKnownHosts(): Promise<void> {
  await call(redisCommands.clearSshKnownHosts());
}

export async function closeConnection(connectionId: string): Promise<void> {
  await call(redisCommands.closeConnection(connectionId));
}

export async function closeConnectionIfCurrent(connectionId: string, connectionToken: string): Promise<void> {
  await call(redisCommands.closeConnectionIfCurrent(connectionId, connectionToken));
}

export function scanKeys(input: ScanKeysInput): Promise<ScanPage> {
  return call(redisCommands.scanKeys(input));
}

export function scanAllKeys(input: ScanAllKeysInput): Promise<KeySummary[]> {
  return call(redisCommands.scanAllKeys(input));
}

export function getClusterTopology(connectionId: string): Promise<ClusterTopology> {
  return call(redisCommands.getClusterTopology(connectionId));
}

export function refreshClusterTopology(connectionId: string): Promise<ClusterTopology> {
  return call(redisCommands.refreshClusterTopology(connectionId));
}

export function exportKeys(input: ExportKeysInput): Promise<ExportedKey[]> {
  return call(redisCommands.exportKeys(input));
}

export function importKeys(input: ImportKeysInput): Promise<number> {
  return call(redisCommands.importKeys(input));
}

export function getInstanceOverview(connectionId: string): Promise<InstanceOverview> {
  return call(redisCommands.getInstanceOverview(connectionId));
}

export function getInstanceDetails(connectionId: string): Promise<InstanceDetails> {
  return call(redisCommands.getInstanceDetails(connectionId));
}

export function getModuleCapabilities(
  connectionId: string,
): Promise<ModuleCapabilities> {
  return call(redisCommands.getModuleCapabilities(connectionId));
}

export function listSearchIndexes(
  connectionId: string,
): Promise<ListSearchIndexesResult> {
  return call(redisCommands.listSearchIndexes(connectionId));
}

export async function createSearchIndex(input: CreateSearchIndexInput): Promise<void> {
  await call(redisCommands.createSearchIndex(input));
}

export function getSearchIndex(input: SearchIndexInput): Promise<SearchIndexInfo> {
  return call(redisCommands.getSearchIndex(input));
}

export async function deleteSearchIndex(input: SearchIndexInput): Promise<void> {
  await call(redisCommands.deleteSearchIndex(input));
}

export function searchKeys(input: SearchQueryInput): Promise<SearchQueryResult> {
  return call(redisCommands.searchKeys(input));
}

export function getKeySearchIndexes(
  input: GetKeySearchIndexesInput,
): Promise<KeySearchIndexSummary[]> {
  return call(redisCommands.getKeySearchIndexes(input));
}

export function analyzeDatabase(
  input: AnalyzeDatabaseInput,
): Promise<DatabaseAnalysisReport> {
  return call(redisCommands.analyzeDatabase(input));
}

export function getDatabaseOverview(connectionId: string): Promise<DatabaseOverview[]> {
  return call(redisCommands.getDatabaseOverview(connectionId));
}

export function selectDatabase(input: SelectDatabaseInput): Promise<ConnectionProfile> {
  return call(redisCommands.selectDatabase(input));
}

export function getSlowLogs(input: GetSlowLogsInput): Promise<SlowLogEntry[]> {
  return call(redisCommands.getSlowLogs(input));
}

export async function clearSlowLogs(connectionId: string): Promise<void> {
  await call(redisCommands.clearSlowLogs(connectionId));
}

export function getSlowLogConfig(connectionId: string): Promise<SlowLogConfig> {
  return call(redisCommands.getSlowLogConfig(connectionId));
}

export function updateSlowLogConfig(
  input: UpdateSlowLogConfigInput,
): Promise<SlowLogConfig> {
  return call(redisCommands.updateSlowLogConfig(input));
}

export function startPubSub(input: StartPubSubInput): Promise<PubSubSession> {
  return call(redisCommands.startPubSub(input));
}

export async function stopPubSub(input: StopPubSubInput): Promise<void> {
  await call(redisCommands.stopPubSub(input));
}

export function publishPubSub(input: PublishPubSubInput): Promise<number> {
  return call(redisCommands.publishPubSub(input));
}

export function startProfiler(input: StartProfilerInput): Promise<ProfilerSession> {
  return call(redisCommands.startProfiler(input));
}

export async function stopProfiler(input: StopProfilerInput): Promise<void> {
  await call(redisCommands.stopProfiler(input));
}

export function listQueryLibrary(): Promise<QueryLibraryItem[]> {
  return call(redisCommands.listQueryLibrary());
}

export function saveQueryLibraryItem(
  input: QueryLibraryItemInput,
): Promise<QueryLibraryItem> {
  return call(redisCommands.saveQueryLibraryItem(input));
}

export async function deleteQueryLibraryItem(id: string): Promise<void> {
  await call(redisCommands.deleteQueryLibraryItem(id));
}

export function getAppSettings(): Promise<AppSettings> {
  if (isBrowserPreview()) {
    return Promise.resolve({
      version: 1,
      theme: "system",
      result_format: "json",
      scan_count: 100,
      continue_on_error: false,
    });
  }
  // theme / result_format 在 Rust 中为 String，读写时均校验为 AppSettings 声明的取值。
  return call(redisCommands.getAppSettings()) as Promise<AppSettings>;
}

export function saveAppSettings(settings: AppSettings): Promise<AppSettings> {
  return call(redisCommands.saveAppSettings(settings)) as Promise<AppSettings>;
}

export function getKey(input: GetKeyInput): Promise<KeyValue> {
  return call(redisCommands.getKey(input));
}

/** Collection and Stream entries are loaded by their dedicated paginated APIs. */
export function getBrowserKey(input: GetKeyInput): Promise<KeyValue> {
  return call(redisCommands.getBrowserKey(input));
}

export function renameBrowserKey(input: RenameKeyInput): Promise<KeyValue> {
  return call(redisCommands.renameBrowserKey(input));
}

export function createArray(input: CreateArrayInput): Promise<KeyValue> {
  return call(redisCommands.createArray(input));
}

export function getArraySummary(input: ArrayKeyInput): Promise<ArraySummary> {
  return call(redisCommands.getArraySummary(input));
}

export function getArrayRange(input: ArrayRangeInput): Promise<ArrayRange> {
  return call(redisCommands.getArrayRange(input));
}

export function scanArray(input: ArrayScanInput): Promise<ArrayScan> {
  return call(redisCommands.scanArray(input));
}

export function getArrayElements(input: ArrayMultiGetInput): Promise<Array<(string | null)>> {
  return call(redisCommands.getArrayElements(input));
}

export function setArrayElement(input: SetArrayElementInput): Promise<ArrayMutationResult> {
  return call(redisCommands.setArrayElement(input));
}

export function appendArrayElements(input: AppendArrayInput): Promise<ArrayMutationResult> {
  return call(redisCommands.appendArrayElements(input));
}

export function deleteArrayElements(
  input: DeleteArrayElementsInput,
): Promise<ArrayMutationResult> {
  return call(redisCommands.deleteArrayElements(input));
}

export function deleteArrayRange(input: DeleteArrayRangeInput): Promise<ArrayMutationResult> {
  return call(redisCommands.deleteArrayRange(input));
}

export function searchArray(input: SearchArrayInput): Promise<ArraySearchResult> {
  return call(redisCommands.searchArray(input));
}

export function aggregateArray(input: AggregateArrayInput): Promise<import("./types").ArrayAggregateResult> {
  return call(redisCommands.aggregateArray(input));
}

export function createVectorSet(input: CreateVectorSetInput): Promise<KeyValue> {
  return call(redisCommands.createVectorSet(input));
}

export async function addVectorSetElements(input: AddVectorSetElementsInput): Promise<void> {
  await call(redisCommands.addVectorSetElements(input));
}

export function getVectorSetSummary(input: VectorSetKeyInput): Promise<VectorSetSummary> {
  return call(redisCommands.getVectorSetSummary(input));
}

export function listVectorSetElements(input: import("./types").ListVectorSetElementsInput): Promise<VectorSetPage> {
  return call(redisCommands.listVectorSetElements(input));
}

export function getVectorSetElement(input: VectorSetElementInput): Promise<VectorSetElement> {
  return call(redisCommands.getVectorSetElement(input));
}

export function setVectorSetAttributes(
  input: SetVectorSetAttributesInput,
): Promise<VectorSetElement> {
  return call(redisCommands.setVectorSetAttributes(input));
}

export async function deleteVectorSetAttributes(input: VectorSetElementInput): Promise<void> {
  await call(redisCommands.deleteVectorSetAttributes(input));
}

export function deleteVectorSetElements(input: DeleteVectorSetElementsInput): Promise<number> {
  return call(redisCommands.deleteVectorSetElements(input));
}

export function searchVectorSet(input: VectorSimilarityQueryInput): Promise<VectorSimilarityResult> {
  // 相似度分数是有限浮点数，不会出现 NaN/Infinity 序列化成的 null。
  return call(redisCommands.searchVectorSet(input)) as Promise<VectorSimilarityResult>;
}

export function downloadVectorEmbedding(input: VectorSetElementInput): Promise<string> {
  return call(redisCommands.downloadVectorEmbedding(input));
}

export function getJsonPath(input: JsonPathInput): Promise<JsonPathValue> {
  return call(redisCommands.getJsonPath(input));
}

export function setKey(input: SetKeyInput): Promise<KeyValue> {
  return call(redisCommands.setKey(input));
}

export function setJsonPath(
  input: SetJsonPathInput,
): Promise<JsonMutationResult> {
  return call(redisCommands.setJsonPath(input));
}

export function createKey(input: CreateKeyInput): Promise<KeyValue> {
  return call(redisCommands.createKey(input));
}

export function renameKey(input: RenameKeyInput): Promise<KeyValue> {
  return call(redisCommands.renameKey(input));
}

export async function deleteKey(input: DeleteKeyInput): Promise<void> {
  await call(redisCommands.deleteKey(input));
}

export function deleteKeys(input: DeleteKeysInput): Promise<number> {
  return call(redisCommands.deleteKeys(input));
}

export function setKeyTtl(input: SetKeyTtlInput): Promise<number> {
  return call(redisCommands.setKeyTtl(input));
}

export function appendJsonArray(
  input: AppendJsonArrayInput,
): Promise<JsonMutationResult> {
  return call(redisCommands.appendJsonArray(input));
}

export function deleteJsonPath(
  input: JsonPathInput,
): Promise<JsonMutationResult> {
  return call(redisCommands.deleteJsonPath(input));
}

export function getKeyInfo(input: KeyInfoInput): Promise<KeyInfo> {
  return call(redisCommands.getKeyInfo(input));
}

export function getStreamConsumerGroups(
  input: GetStreamConsumerGroupsInput,
): Promise<StreamConsumerGroup[]> {
  return call(redisCommands.getStreamConsumerGroups(input));
}

export async function createStreamConsumerGroup(
  input: CreateStreamConsumerGroupInput,
): Promise<void> {
  await call(redisCommands.createStreamConsumerGroup(input));
}

export function deleteStreamConsumerGroup(
  input: DeleteStreamConsumerGroupInput,
): Promise<number> {
  return call(redisCommands.deleteStreamConsumerGroup(input));
}

export function getStreamConsumers(input: GetStreamConsumersInput): Promise<StreamConsumer[]> {
  return call(redisCommands.getStreamConsumers(input));
}

export function getStreamPendingEntries(
  input: GetStreamPendingEntriesInput,
): Promise<StreamPendingEntry[]> {
  return call(redisCommands.getStreamPendingEntries(input));
}

export function acknowledgeStreamPendingEntries(
  input: AcknowledgeStreamPendingEntriesInput,
): Promise<number> {
  return call(redisCommands.acknowledgeStreamPendingEntries(input));
}

export function deleteStreamConsumer(input: DeleteStreamConsumerInput): Promise<number> {
  return call(redisCommands.deleteStreamConsumer(input));
}

export function executeCommand(input: ExecuteCommandInput): Promise<CommandResult> {
  return call(redisCommands.executeCommand(input));
}

export function executeCommands(
  input: ExecuteCommandsInput,
): Promise<CommandExecutionItem[]> {
  return call(redisCommands.executeCommands(input));
}

export function getCommandCatalog(): Promise<CommandDefinition[]> {
  return call(redisCommands.getCommandCatalog());
}

export function listCommandHistory(connectionId: string): Promise<CommandHistoryEntry[]> {
  return call(redisCommands.listCommandHistory(connectionId));
}

export async function saveCommandHistory(input: SaveCommandHistoryInput): Promise<void> {
  await call(redisCommands.saveCommandHistory(input));
}

export async function deleteCommandHistory(input: import("./types").DeleteCommandHistoryInput): Promise<void> {
  await call(redisCommands.deleteCommandHistory(input));
}

export async function clearCommandHistory(input: import("./types").ClearCommandHistoryInput): Promise<void> {
  await call(redisCommands.clearCommandHistory(input));
}

export function claimStreamPendingEntries(
  input: import("./types").ClaimStreamPendingEntriesInput,
): Promise<string[]> {
  return call(redisCommands.claimStreamPendingEntries(input));
}
