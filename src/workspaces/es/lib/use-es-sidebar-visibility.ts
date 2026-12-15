import { useCallback, useEffect, useState } from "react";
import {
  isConsoleSidebarToggleShortcut,
  readStoredConsoleSidebarVisible,
  writeStoredConsoleSidebarVisible,
} from "./console-sidebar";

export function useEsSidebarVisibility(active: boolean) {
  const [sidebarVisible, setSidebarVisible] = useState<boolean>(() =>
    readStoredConsoleSidebarVisible(),
  );

  const setVisible = useCallback((next: boolean | ((current: boolean) => boolean)) => {
    setSidebarVisible((current) => {
      const resolved = typeof next === "function" ? next(current) : next;
      writeStoredConsoleSidebarVisible(resolved);
      return resolved;
    });
  }, []);

  const toggleSidebar = useCallback(() => {
    setVisible((current) => !current);
  }, [setVisible]);

  useEffect(() => {
    if (!active) return;
    const onToggle = () => {
      toggleSidebar();
    };
    window.addEventListener("cs:es-toggle-sidebar", onToggle);
    return () => window.removeEventListener("cs:es-toggle-sidebar", onToggle);
  }, [active, toggleSidebar]);

  useEffect(() => {
    if (!active) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isConsoleSidebarToggleShortcut(event)) return;
      event.preventDefault();
      toggleSidebar();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [active, toggleSidebar]);

  return {
    sidebarVisible,
    setSidebarVisible: setVisible,
    toggleSidebar,
  };
}
