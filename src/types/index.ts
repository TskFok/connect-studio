export type {
  AppInfo,
} from "../ipc/bindings";
export type WorkspaceId = "term" | "db" | "redis" | "es" | "api";

/** 全局搜索中的一个连接。 */
export interface PaletteItem {
  /** 分组标题。 */
  group: string;
  name: string;
  /** 名称右侧的说明，也参与搜索。 */
  hint: string;
  workspace: WorkspaceId;
  connectionId: string;
}
