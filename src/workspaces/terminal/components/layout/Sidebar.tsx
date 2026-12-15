import { useCallback, useRef } from "react";
import { NavLink } from "react-router-dom";
import {
  Server,
  FolderOpen,
  Terminal,
  Settings,
  ScrollText,
  ChevronsLeft,
  ChevronsRight,
} from "lucide-react";
import { cn } from "@terminal/lib/utils";
import { useAppStore } from "@terminal/store";
import { ScrollArea } from "@terminal/components/ui/scroll-area";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@terminal/components/ui/tooltip";
import { useSidebarResize } from "../../../../hooks/useSidebarResize";

const TERMINAL_SIDEBAR_STORAGE_KEY = "cs.terminal.sidebar-width";
const TERMINAL_SIDEBAR_COLLAPSED_WIDTH = 68;
const TERMINAL_SIDEBAR_DEFAULT_WIDTH = 220;
const TERMINAL_SIDEBAR_MIN_WIDTH = 180;
const TERMINAL_SIDEBAR_MAX_WIDTH = 480;

const navItems = [
  {
    label: "连接管理",
    icon: Server,
    path: "/connections",
  },
  {
    label: "文件传输",
    icon: FolderOpen,
    path: "/file-transfer",
  },
  {
    label: "终端",
    icon: Terminal,
    path: "/terminal",
  },
  {
    label: "设置",
    icon: Settings,
    path: "/settings",
  },
  {
    label: "诊断日志",
    icon: ScrollText,
    path: "/diagnostics",
  },
];

export function Sidebar() {
  const collapsed = useAppStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);
  const asideRef = useRef<HTMLElement>(null);

  const previewSidebarWidth = useCallback((nextWidth: number) => {
    if (asideRef.current) {
      asideRef.current.style.width = `${nextWidth}px`;
    }
  }, []);

  const {
    width: sidebarWidth,
    isDragging: sidebarResizing,
    onMouseDown: handleSidebarResizeStart,
    resetWidth: handleSidebarWidthReset,
  } = useSidebarResize({
    storageKey: TERMINAL_SIDEBAR_STORAGE_KEY,
    defaultWidth: TERMINAL_SIDEBAR_DEFAULT_WIDTH,
    minWidth: TERMINAL_SIDEBAR_MIN_WIDTH,
    maxWidth: TERMINAL_SIDEBAR_MAX_WIDTH,
    disabled: collapsed,
    onPreview: previewSidebarWidth,
  });

  return (
    <>
      <aside
        ref={asideRef}
        style={{
          width: collapsed ? TERMINAL_SIDEBAR_COLLAPSED_WIDTH : sidebarWidth,
        }}
        className={cn(
          "flex h-full min-h-0 shrink-0 flex-col overflow-hidden bg-transparent",
          sidebarResizing
            ? "transition-none"
            : "transition-[width] duration-300 ease-in-out motion-reduce:transition-none"
        )}
      >
        <ScrollArea className="min-h-0 flex-1">
          <nav aria-label="终端功能导航" className="flex flex-col gap-1 px-1 py-2">
            {navItems.map((item) => {
              const link = (
                <NavLink
                  key={item.path}
                  to={item.path}
                  aria-label={collapsed ? item.label : undefined}
                  className={({ isActive }) =>
                    cn(
                      "terminal-focus terminal-side-pill cs-side-pill",
                      isActive && "is-on",
                      collapsed && "justify-center"
                    )
                  }
                >
                  <item.icon className="h-4 w-4 shrink-0" />
                  {!collapsed && <span className="truncate">{item.label}</span>}
                </NavLink>
              );

              if (collapsed) {
                return (
                  <Tooltip key={item.path} delayDuration={0}>
                    <TooltipTrigger asChild>{link}</TooltipTrigger>
                    <TooltipContent side="right" sideOffset={10}>
                      {item.label}
                    </TooltipContent>
                  </Tooltip>
                );
              }

              return link;
            })}
          </nav>
        </ScrollArea>

        <div className="px-1 py-2">
          <button
            type="button"
            aria-label={collapsed ? "展开侧栏" : "收起侧栏"}
            onClick={toggleSidebar}
            className="terminal-focus cs-side-pill w-full justify-center"
          >
            {collapsed ? (
              <ChevronsRight className="h-4 w-4" />
            ) : (
              <>
                <ChevronsLeft className="h-4 w-4 shrink-0" />
                <span className="truncate">收起侧栏</span>
              </>
            )}
          </button>
        </div>
      </aside>
      {collapsed ? (
        <div className="w-[10px] shrink-0" aria-hidden="true" />
      ) : (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
          aria-valuemin={TERMINAL_SIDEBAR_MIN_WIDTH}
          aria-valuemax={TERMINAL_SIDEBAR_MAX_WIDTH}
          aria-valuenow={sidebarWidth}
          title="拖动调整宽度，双击恢复默认宽度"
          className={cn(
            "cs-side-resizer terminal-sidebar-resizer",
            sidebarResizing && "is-dragging"
          )}
          onMouseDown={handleSidebarResizeStart}
          onDoubleClick={handleSidebarWidthReset}
        />
      )}
    </>
  );
}
