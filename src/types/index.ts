
export type {
  AppInfo,
} from "../ipc/bindings";
export type WorkspaceId = "term" | "db" | "redis" | "es" | "api";

export type ProtoId = "db" | "redis" | "es";

export interface PaletteItem {
  g: string;
  n: string;
  h: string;
  p: ProtoId;
  t: 0 | 1;
  dbConnectionId?: string | null;
  esConnectionId?: string;
  redisConnectionId?: string;
}

