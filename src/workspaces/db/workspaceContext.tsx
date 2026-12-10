import { createContext, useContext } from "react";
import type { ThemeMode } from "./stores/themeStore";

export interface DbWorkspaceContextValue {
  active: boolean;
  theme: ThemeMode;
  onThemeChange?: (theme: ThemeMode) => void;
  onOpenTerminalSsh?: () => void;
  terminalSshRefreshSeq: number;
}

export const DbWorkspaceContext = createContext<DbWorkspaceContextValue>({
  active: true,
  theme: "dark",
  terminalSshRefreshSeq: 0,
});

export function useDbWorkspaceContext(): DbWorkspaceContextValue {
  return useContext(DbWorkspaceContext);
}

export function useDbWorkspaceActive(): boolean {
  return useContext(DbWorkspaceContext).active;
}
