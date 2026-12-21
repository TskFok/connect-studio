import { redisCommands } from "../../lib/binaryIpc";
export interface StreamEntryField { field: string; value: string }
export interface StreamEntryRecord { id: string; fields: StreamEntryField[] }
export interface StreamEntriesPage { entries: StreamEntryRecord[]; next_cursor: string | null; has_more: boolean }
export interface GetStreamEntriesInput { connection_id: string; key: string; start: string; end: string; cursor: string | null; count: number; reverse: boolean }
export interface AddStreamEntryInput { connection_id: string; key: string; id: string; fields: StreamEntryField[] }
export interface DeleteStreamEntriesInput { connection_id: string; key: string; ids: string[] }
export const getStreamEntries = (input: GetStreamEntriesInput): Promise<StreamEntriesPage> => redisCommands.getStreamEntries(input);
export const addStreamEntry = (input: AddStreamEntryInput) => redisCommands.addStreamEntry(input);
export const deleteStreamEntries = (input: DeleteStreamEntriesInput) => redisCommands.deleteStreamEntries(input);
