import { createContext, useContext } from "react";
import type { TerminalSshHostSummary } from "./lib/types";

export interface RedisWorkspaceContextValue {
  /** Whether the Redis workspace is currently active in Connect Studio. Defaults to true for standalone component tests. */
  active: boolean;
  /** Workspace theme. Standalone components inherit the host theme. */
  theme?: "light" | "dark";
  /** Whether running inside Connect Studio with Terminal SSH host reuse enabled. */
  terminalSshEnabled: boolean;
  /** Maintained SSH hosts from Connect Studio Terminal workspace. */
  terminalSshHosts: TerminalSshHostSummary[];
  /** Whether Terminal SSH host list is currently loading. */
  terminalSshLoading: boolean;
  /** Why the Terminal SSH host list could not be read; null when the last read succeeded. */
  terminalSshError: string | null;
  /** Reload maintained SSH hosts from Terminal workspace. */
  refreshTerminalSshHosts: () => Promise<void>;
  /** Navigate to Terminal workspace to create or manage SSH hosts. */
  onOpenTerminalSsh?: () => void;
}

const defaultContext: RedisWorkspaceContextValue = {
  active: true,
  terminalSshEnabled: false,
  terminalSshHosts: [],
  terminalSshLoading: false,
  terminalSshError: null,
  refreshTerminalSshHosts: async () => undefined,
};

export const RedisWorkspaceContext =
  createContext<RedisWorkspaceContextValue>(defaultContext);

export function useRedisWorkspaceContext(): RedisWorkspaceContextValue {
  return useContext(RedisWorkspaceContext);
}
