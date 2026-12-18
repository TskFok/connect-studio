export const CONSOLE_SIDEBAR_VISIBLE_STORAGE_KEY = "esx.console.sidebarVisible";

export type ConsoleContextBreadcrumb = {
  connectionName: string;
  requestName: string | null;
};

export type ConsoleContextBreadcrumbSegmentKind = "connection" | "request";

export type ConsoleContextBreadcrumbSegment = {
  kind: ConsoleContextBreadcrumbSegmentKind;
  label: string;
  requestId?: string;
};

export type KeyboardShortcutEvent = Pick<
  KeyboardEvent,
  "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "isComposing"
>;

export function readStoredConsoleSidebarVisible(): boolean {
  if (typeof window === "undefined") {
    return true;
  }

  try {
    const raw = window.localStorage.getItem(CONSOLE_SIDEBAR_VISIBLE_STORAGE_KEY);
    if (raw === "false") {
      return false;
    }
    if (raw === "true") {
      return true;
    }
    return true;
  } catch {
    return true;
  }
}

export function writeStoredConsoleSidebarVisible(visible: boolean): void {
  if (typeof window === "undefined") {
    return;
  }

  try {
    window.localStorage.setItem(CONSOLE_SIDEBAR_VISIBLE_STORAGE_KEY, String(visible));
  } catch {
    /* ignore */
  }
}

export function isConsoleSidebarToggleShortcut(event: KeyboardShortcutEvent): boolean {
  if (event.isComposing) {
    return false;
  }

  if (event.key !== "b" && event.key !== "B") {
    return false;
  }

  if (!event.metaKey && !event.ctrlKey) {
    return false;
  }

  if (event.altKey || event.shiftKey) {
    return false;
  }

  return true;
}

export function buildConsoleContextBreadcrumb(params: {
  connectionName: string;
  savedRequestName?: string | null;
  draftName?: string | null;
}): ConsoleContextBreadcrumb {
  const requestName = params.savedRequestName?.trim() || params.draftName?.trim() || null;

  return {
    connectionName: params.connectionName,
    requestName,
  };
}

export function formatConsoleContextBreadcrumbSegments(breadcrumb: ConsoleContextBreadcrumb): string[] {
  const segments = [breadcrumb.connectionName];

  if (breadcrumb.requestName) {
    segments.push(breadcrumb.requestName);
  }

  return segments;
}

export function buildConsoleContextBreadcrumbSegments(params: {
  connectionName: string;
  savedRequest?: { id: string; name: string } | null;
  draftName?: string | null;
}): ConsoleContextBreadcrumbSegment[] {
  const segments: ConsoleContextBreadcrumbSegment[] = [
    {
      kind: "connection",
      label: params.connectionName,
    },
  ];

  const requestName = params.savedRequest?.name.trim() || params.draftName?.trim() || null;
  if (requestName) {
    segments.push({
      kind: "request",
      label: requestName,
      requestId: params.savedRequest?.id,
    });
  }

  return segments;
}
