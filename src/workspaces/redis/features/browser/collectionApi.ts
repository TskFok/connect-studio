import { redisCommands, type BrowserInput } from "../../lib/binaryIpc";
import type {
  CollectionEntry_Serialize,
  CollectionMutation as CollectionMutationIpc,
  CollectionMutationInput as CollectionMutationInputIpc,
  CollectionPageInput_Deserialize,
  CollectionPage_Serialize,
} from "../../../../ipc/bindings";

export type {
  CollectionKind,
  CollectionOrder,
} from "../../../../ipc/bindings";

export type CollectionEntry = CollectionEntry_Serialize;
export type CollectionPage = CollectionPage_Serialize;
export type CollectionPageInput = BrowserInput<CollectionPageInput_Deserialize>;

/** 绑定把 f64 生成为可空，但 Rust 不接受 null 分值，提交时必须是数字。 */
type WithNumericScore<T> = T extends { score: number | null } ? Omit<T, "score"> & { score: number } : T;
export type CollectionMutation = WithNumericScore<CollectionMutationIpc>;
export type CollectionMutationInput = Omit<BrowserInput<CollectionMutationInputIpc>, "mutation"> & {
  mutation: CollectionMutation;
};

export function getCollectionPage(input: CollectionPageInput): Promise<CollectionPage> {
  return redisCommands.getCollectionPage(input);
}

export function mutateCollection(input: CollectionMutationInput) {
  return redisCommands.mutateCollection(input);
}

export function getListEntry(input: { connection_id: string; key: string; index: string }): Promise<CollectionEntry | null> {
  return redisCommands.getListEntry(input);
}
