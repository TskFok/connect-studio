import { redisCommands, type BrowserInput } from "../../lib/binaryIpc";
import type {
  AddStreamEntryInput as AddStreamEntryInputIpc,
  DeleteStreamEntriesInput as DeleteStreamEntriesInputIpc,
  GetStreamEntriesInput_Serialize,
  StreamEntriesPage_Serialize,
} from "../../../../ipc/bindings";

export type {
  StreamEntryField,
  StreamEntryRecord,
} from "../../../../ipc/bindings";

export type StreamEntriesPage = StreamEntriesPage_Serialize;
// 使用 `_Serialize` 形态，要求调用方明确给出 cursor。
export type GetStreamEntriesInput = BrowserInput<GetStreamEntriesInput_Serialize>;
export type AddStreamEntryInput = BrowserInput<AddStreamEntryInputIpc>;
export type DeleteStreamEntriesInput = BrowserInput<DeleteStreamEntriesInputIpc>;
export const getStreamEntries = (input: GetStreamEntriesInput): Promise<StreamEntriesPage> => redisCommands.getStreamEntries(input);
export const addStreamEntry = (input: AddStreamEntryInput) => redisCommands.addStreamEntry(input);
export const deleteStreamEntries = (input: DeleteStreamEntriesInput) => redisCommands.deleteStreamEntries(input);
