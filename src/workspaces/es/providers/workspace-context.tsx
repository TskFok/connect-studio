import { createContext, useContext, type PropsWithChildren } from "react";
import type { ConnectionProfile, SshProfile } from "../types/connections";

export type EsHostContextValue = {
  /** 当前 ES 视图是否处于可见激活态（用于全局快捷键与 Monaco 重排隔离）。 */
  active: boolean;
  /** 当前宿主主题。 */
  theme: "light" | "dark";
  /** 返回数据工作台首页（data-dview="home"）。 */
  onBackToDataHome?: () => void;
  /** 跳转至终端工作台管理 SSH 主机。 */
  onOpenTerminalSsh?: () => void;
  /** 将已保存 ES 连接及解析后的 SSH 列表同步给数据工作台首页。 */
  onConnectionsChange?: (connections: ConnectionProfile[], sshProfiles: SshProfile[]) => void;
};

const DEFAULT_ES_HOST: EsHostContextValue = {
  active: true,
  theme: "light",
};

const EsHostContext = createContext<EsHostContextValue>(DEFAULT_ES_HOST);

export function EsHostProvider({
  value,
  children,
}: PropsWithChildren<{ value: EsHostContextValue }>) {
  return <EsHostContext.Provider value={value}>{children}</EsHostContext.Provider>;
}

export function useEsHost(): EsHostContextValue {
  return useContext(EsHostContext);
}
