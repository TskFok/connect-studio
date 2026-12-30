import { isTauri } from "@tauri-apps/api/core";
import { commands } from "../../../ipc/bindings";
import type { QueryLibraryItem } from "./types";
import type {
  ConnectionTag,
} from "../../../ipc/bindings";

export type {
  ConnectionTag,
} from "../../../ipc/bindings";

function isBrowserPreview(): boolean {
  return (
    typeof window !== "undefined" &&
    import.meta.env.MODE !== "test" &&
    !isTauri()
  );
}

export type ConnectionTags = Record<string, ConnectionTag[]>;
export interface QueryPackageDocument {
  format: "redix-query-library";
  version: 1;
  items: { name: string; command: string; tags: string[] }[];
}

export const listConnectionTags = () =>
  isBrowserPreview()
    ? Promise.resolve<ConnectionTags>({})
    : commands.listConnectionTags();
export const saveConnectionTags = (connectionId: string, tags: ConnectionTag[]): Promise<ConnectionTag[]> =>
  commands.saveConnectionTags({ connection_id: connectionId, tags });
// format / version 在 Rust 中为 String / u32，导入时校验为固定取值。
export const exportQueryPackage = (): Promise<QueryPackageDocument> =>
  commands.exportQueryPackage() as Promise<QueryPackageDocument>;
export const importQueryPackage = (content: string): Promise<QueryLibraryItem[]> =>
  commands.importQueryPackage(content);
