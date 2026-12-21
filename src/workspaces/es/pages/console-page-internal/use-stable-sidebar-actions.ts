import { useLayoutEffect, useMemo, useRef } from "react";
import {
  type ConsoleSidebarPanelProps,
} from "../../components/console/console-sidebar-panel";

export type SidebarActions = Pick<
  ConsoleSidebarPanelProps,
  | "onClose" | "onBackToConnections" | "onCreateRequest" | "onExportClick"
  | "onImportFileSelected" | "onSelectSavedRequest" | "onEditRequest"
  | "onDuplicateRequest" | "onDeleteRequest" | "onReorderRequests"
  | "onToggleSelectionMode" | "onToggleRequestSelection" | "onSelectAllVisible"
  | "onClearSelection" | "onOpenBulkTags"
>;

export function useStableSidebarActions(actions: SidebarActions): SidebarActions {
  const latest = useRef(actions);
  useLayoutEffect(() => { latest.current = actions; });
  return useMemo<SidebarActions>(() => ({
    onClose: () => latest.current.onClose(),
    onBackToConnections: () => latest.current.onBackToConnections(),
    onCreateRequest: () => latest.current.onCreateRequest(),
    onExportClick: () => latest.current.onExportClick(),
    onImportFileSelected: (file) => latest.current.onImportFileSelected(file),
    onSelectSavedRequest: (id) => latest.current.onSelectSavedRequest(id),
    onEditRequest: (request) => latest.current.onEditRequest(request),
    onDuplicateRequest: (id, name) => latest.current.onDuplicateRequest(id, name),
    onDeleteRequest: (request) => latest.current.onDeleteRequest(request),
    onReorderRequests: (ids) => latest.current.onReorderRequests(ids),
    onToggleSelectionMode: () => latest.current.onToggleSelectionMode(),
    onToggleRequestSelection: (id) => latest.current.onToggleRequestSelection(id),
    onSelectAllVisible: (ids) => latest.current.onSelectAllVisible(ids),
    onClearSelection: () => latest.current.onClearSelection(),
    onOpenBulkTags: () => latest.current.onOpenBulkTags(),
  }), []);
}
