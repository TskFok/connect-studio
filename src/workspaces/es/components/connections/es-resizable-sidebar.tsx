import { useCallback, useRef } from "react";
import type { ReactNode } from "react";
import { useSidebarResize } from "../../../../hooks/useSidebarResize";

export const ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY = "esx.home.sidebarWidth";
export const ES_HOME_SIDEBAR_WIDTH_DEFAULT = 240;
export const ES_HOME_SIDEBAR_WIDTH_MIN = 200;
export const ES_HOME_SIDEBAR_WIDTH_MAX = 420;

export type EsResizableSidebarProps = {
  children: ReactNode;
  ariaLabel?: string;
};

/** ES 首页类页面（连接管理、错误日志）共用的可拖拽调宽侧栏，宽度持久化，双击分隔条恢复默认。 */
export function EsResizableSidebar({
  children,
  ariaLabel = "Elasticsearch 侧边栏",
}: EsResizableSidebarProps) {
  const asideRef = useRef<HTMLElement>(null);

  const previewWidth = useCallback((nextWidth: number) => {
    if (asideRef.current) {
      asideRef.current.style.width = `${nextWidth}px`;
    }
  }, []);

  const { width, isDragging, onMouseDown, resetWidth } = useSidebarResize({
    storageKey: ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY,
    defaultWidth: ES_HOME_SIDEBAR_WIDTH_DEFAULT,
    minWidth: ES_HOME_SIDEBAR_WIDTH_MIN,
    maxWidth: ES_HOME_SIDEBAR_WIDTH_MAX,
    onPreview: previewWidth,
  });

  return (
    <>
      <aside
        ref={asideRef}
        className="app-sidebar flex"
        aria-label={ariaLabel}
        style={{ width }}
      >
        {children}
      </aside>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
        aria-valuemin={ES_HOME_SIDEBAR_WIDTH_MIN}
        aria-valuemax={ES_HOME_SIDEBAR_WIDTH_MAX}
        aria-valuenow={width}
        title="拖动调整宽度，双击恢复默认宽度"
        className={`cs-side-resizer es-sidebar-resizer${isDragging ? " is-dragging" : ""}`}
        onMouseDown={onMouseDown}
        onDoubleClick={resetWidth}
      />
    </>
  );
}
