import { useCallback, useRef } from "react";
import type { ReactNode } from "react";
import { useSidebarResize } from "../../../../hooks/useSidebarResize";

/** 沿用控制台原有的存储 key，保留用户已调好的宽度；首页与控制台共用同一宽度。 */
export const ES_SIDEBAR_WIDTH_STORAGE_KEY = "esx.console.sidebarWidth";
export const ES_SIDEBAR_WIDTH_DEFAULT = 280;
export const ES_SIDEBAR_WIDTH_MIN = 220;
export const ES_SIDEBAR_WIDTH_MAX = 480;

export type EsResizableSidebarProps = {
  children: ReactNode;
  ariaLabel?: string;
  className?: string;
};

/** ES 工作台（连接管理、错误日志、控制台）共用的可拖拽调宽侧栏，宽度持久化，双击分隔条恢复默认。 */
export function EsResizableSidebar({
  children,
  ariaLabel = "Elasticsearch 侧边栏",
  className = "app-sidebar flex",
}: EsResizableSidebarProps) {
  const asideRef = useRef<HTMLElement>(null);

  const previewWidth = useCallback((nextWidth: number) => {
    if (asideRef.current) {
      asideRef.current.style.width = `${nextWidth}px`;
    }
  }, []);

  const { width, isDragging, onMouseDown, resetWidth } = useSidebarResize({
    storageKey: ES_SIDEBAR_WIDTH_STORAGE_KEY,
    defaultWidth: ES_SIDEBAR_WIDTH_DEFAULT,
    minWidth: ES_SIDEBAR_WIDTH_MIN,
    maxWidth: ES_SIDEBAR_WIDTH_MAX,
    onPreview: previewWidth,
  });

  return (
    <>
      <aside
        ref={asideRef}
        className={className}
        aria-label={ariaLabel}
        style={{ width }}
      >
        {children}
      </aside>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
        aria-valuemin={ES_SIDEBAR_WIDTH_MIN}
        aria-valuemax={ES_SIDEBAR_WIDTH_MAX}
        aria-valuenow={width}
        title="拖动调整宽度，双击恢复默认宽度"
        className={`cs-side-resizer es-sidebar-resizer${isDragging ? " is-dragging" : ""}`}
        onMouseDown={onMouseDown}
        onDoubleClick={resetWidth}
      />
    </>
  );
}
