import { useEffect, useState } from "react";
import { type EsWorkspaceSection } from "../../components/es-sheet-navigation";
import {
  isConsoleAiAnalysisShortcut,
  isConsoleShortcutsHelpShortcut,
  shouldIgnoreConsoleShortcutTarget,
} from "../../lib/console-shortcuts";
import {
  isConsoleSidebarToggleShortcut,
  readStoredConsoleSidebarVisible,
  writeStoredConsoleSidebarVisible,
} from "../../lib/console-sidebar";
import {
  flagsFromConsoleRightPaneMode,
  readInitialConsoleRightPaneMode,
  removeConsoleRightPaneOpenParams,
  resolveConsoleRightPaneFromSearch,
  writeStoredConsoleRightPaneMode,
  type ConsoleWorkspaceRightPaneMode,
} from "../../lib/console-error-logs-panel";
import { useEsHost } from "../../providers/workspace-context";
import type { MutableRefObject } from "react";
import type { Location, NavigateFunction } from "react-router-dom";

/**
 * 控制台布局：侧边栏（桌面停靠 / 移动抽屉）、右侧面板模式（工作区/错误日志/状态/治理）、
 * 快捷键与 URL 参数驱动的面板切换。
 */
export function useConsoleLayout({
  host,
  location,
  navigate,
  isLgSplit,
  triggerAnalysisRef,
}: {
  host: ReturnType<typeof useEsHost>;
  location: Location;
  navigate: NavigateFunction;
  isLgSplit: boolean;
  triggerAnalysisRef: MutableRefObject<() => void>;
}) {
  const [sidebarVisible, setSidebarVisible] = useState(readStoredConsoleSidebarVisible);
  const [rightPaneMode, setRightPaneMode] = useState(() => readInitialConsoleRightPaneMode(location.search));
  const { logsVisible, statusVisible, adminVisible } = flagsFromConsoleRightPaneMode(rightPaneMode);
  const [mobileDrawerOpen, setMobileDrawerOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);

  useEffect(() => {
    const toggleSidebar = () => {
      if (isLgSplit) {
        setSidebarVisible((current) => {
          const next = !current;
          writeStoredConsoleSidebarVisible(next);
          return next;
        });
      } else {
        setMobileDrawerOpen((current) => !current);
      }
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (!host.active) {
        return;
      }

      const target = event.target as HTMLElement | null;
      const inDialog = Boolean(target?.closest('[role="dialog"]'));

      if (isConsoleSidebarToggleShortcut(event)) {
        if (inDialog) {
          return;
        }

        event.preventDefault();
        toggleSidebar();
        return;
      }

      if (isConsoleShortcutsHelpShortcut(event)) {
        if (shouldIgnoreConsoleShortcutTarget(target)) {
          return;
        }

        event.preventDefault();
        setShortcutsOpen((current) => !current);
        return;
      }

      if (isConsoleAiAnalysisShortcut(event)) {
        if (inDialog || shouldIgnoreConsoleShortcutTarget(target)) {
          return;
        }

        event.preventDefault();
        triggerAnalysisRef.current();
      }
    };

    const handleHostToggleSidebar = () => {
      if (!host.active) return;
      toggleSidebar();
    };

    window.addEventListener("keydown", handleKeyDown);
    window.addEventListener("cs:es-toggle-sidebar", handleHostToggleSidebar);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("cs:es-toggle-sidebar", handleHostToggleSidebar);
    };
  }, [host.active, isLgSplit, triggerAnalysisRef]);

  useEffect(() => {
    if (isLgSplit) {
      setMobileDrawerOpen(false);
    }
  }, [isLgSplit]);

  useEffect(() => {
    const nextMode = resolveConsoleRightPaneFromSearch(location.search);
    if (!nextMode) {
      return;
    }

    applyRightPaneMode(nextMode);

    navigate(
      { pathname: location.pathname, search: removeConsoleRightPaneOpenParams(location.search) },
      { replace: true },
    );
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 只响应 URL 参数变化
  }, [location.pathname, location.search, navigate]);

  function openSidebar() {
    if (isLgSplit) {
      setSidebarVisible(true);
      writeStoredConsoleSidebarVisible(true);
      return;
    }

    setMobileDrawerOpen(true);
  }

  function closeSidebar() {
    if (isLgSplit) {
      setSidebarVisible(false);
      writeStoredConsoleSidebarVisible(false);
      return;
    }

    setMobileDrawerOpen(false);
  }

  function toggleSidebar() {
    if (isLgSplit) {
      setSidebarVisible((current) => {
        const next = !current;
        writeStoredConsoleSidebarVisible(next);
        return next;
      });
      return;
    }

    setMobileDrawerOpen((current) => !current);
  }

  function applyRightPaneMode(mode: ConsoleWorkspaceRightPaneMode) {
    setRightPaneMode(mode);
    writeStoredConsoleRightPaneMode(mode);
    if (mode !== "workspace" && !isLgSplit) {
      setMobileDrawerOpen(false);
    }
  }

  function setErrorLogsOpen(next: boolean) {
    applyRightPaneMode(next ? "error-logs" : "workspace");
  }

  function setStatusOpen(next: boolean) {
    applyRightPaneMode(next ? "status" : "workspace");
  }

  function setAdminOpen(next: boolean) {
    applyRightPaneMode(next ? "admin" : "workspace");
  }

  function handleSheetNavigation(section: EsWorkspaceSection) {
    if (section === "connections") {
      navigate("/connections");
      return;
    }

    applyRightPaneMode(section === rightPaneMode ? "workspace" : section);
    if (!isLgSplit) setMobileDrawerOpen(false);
  }

  return {
    sidebarVisible,
    rightPaneMode,
    logsVisible,
    statusVisible,
    adminVisible,
    mobileDrawerOpen,
    setMobileDrawerOpen,
    shortcutsOpen,
    setShortcutsOpen,
    openSidebar,
    closeSidebar,
    toggleSidebar,
    applyRightPaneMode,
    setErrorLogsOpen,
    setStatusOpen,
    setAdminOpen,
    handleSheetNavigation,
  };
}
