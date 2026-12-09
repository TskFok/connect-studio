export type WorkspaceId = "term" | "data" | "api";

export type ProtoId = "db" | "redis" | "es";

export type ConnTypeId = "mysql" | "pg" | "redis" | "es";

export type EnvKey = "prod" | "staging" | "dev" | "arch";

export type ConnErrorKind = "timeout" | "auth" | null;

export type ConnFilterId =
  | "all"
  | "online"
  | "tunnel"
  | "local"
  | "bad"
  | "timeout"
  | "auth"
  | ConnTypeId;

export type SortKey = "recent" | "name" | "lat";

export type ViewMode = "list" | "card";

export type RunState = "ok" | "run" | "fail";

export type ConnSourceMode = "ssh" | "local";

export interface ConnTypeMeta {
  n: string;
  port: string;
  c: string;
  ic: string;
  proto: ProtoId;
}

export interface EnvGroup {
  k: EnvKey;
  n: string;
  net: string;
  cnt: number;
}

export interface ConnItem {
  n: string;
  t: ConnTypeId;
  h: string;
  g: EnvKey;
  src: string;
  star: number;
  on: boolean;
  err: ConnErrorKind;
  ms: number;
  last: number;
  tags: string[];
}

export interface HostItem {
  n: string;
  a: string;
  g: "prod" | "staging" | "dev";
  on: boolean;
  s: number;
}

export interface ProtoConfig {
  navTitle: string;
  editorTitle: string;
  on: number;
  unit: string;
  ro: string;
  nav: [string, string][];
  editor: () => { lines: string[] };
  meta: string;
  result: () => string;
  insp: () => [string, string][];
}

export interface NewConnTypeTemplate {
  color: string;
  icon: string;
  name: string;
  host: string;
  port: string;
  user: string;
  db: string;
  fields: [string, string, string][];
}

export interface PaletteItem {
  g: string;
  n: string;
  h: string;
  p: ProtoId;
  t: 0 | 1;
}

export interface DataViewState {
  f: ConnFilterId;
  q: string;
  sort: SortKey;
  view: ViewMode;
  sel: string[];
  open: Record<string, boolean>;
  full: Record<string, boolean>;
  pinManual: boolean | null;
}

export interface AppInfo {
  name: string;
  version: string;
}
