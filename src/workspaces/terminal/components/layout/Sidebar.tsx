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

  return (
    <aside
      className={cn(
        "flex h-full shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground transition-all duration-300 ease-in-out",
        collapsed ? "w-[68px]" : "w-[220px]"
      )}
    >
      <ScrollArea className="flex-1 py-3">
        <nav className="flex flex-col gap-1 px-2">
          {!collapsed && (
            <span className="mb-1 px-3 text-[length:var(--cs-font-size-xs)] font-semibold text-sidebar-foreground">
              菜单
            </span>
          )}
          {navItems.map((item) => {
            const link = (
              <NavLink
                key={item.path}
                to={item.path}
                aria-label={collapsed ? item.label : undefined}
                className={({ isActive }) =>
                  cn(
                    "group terminal-focus flex min-h-[var(--cs-control-md)] items-center gap-2 rounded-md px-3 font-medium transition-colors",
                    isActive
                      ? "bg-sidebar-accent font-semibold text-foreground"
                      : "text-sidebar-foreground hover:bg-surface-muted hover:text-foreground",
                    collapsed && "justify-center px-0"
                  )
                }
              >
                <item.icon className="h-4 w-4 shrink-0 group-aria-[current=page]:text-sidebar-primary" />
                {!collapsed && <span>{item.label}</span>}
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

      <div className="border-t border-sidebar-border p-2">
        <button
          type="button"
          aria-label={collapsed ? "展开侧栏" : "收起侧栏"}
          onClick={toggleSidebar}
          className="terminal-focus flex min-h-[var(--cs-control-md)] w-full items-center justify-center gap-2 rounded-md px-3 text-sidebar-foreground transition-colors hover:bg-surface-muted hover:text-foreground"
        >
          {collapsed ? (
            <ChevronsRight className="h-4 w-4" />
          ) : (
            <>
              <ChevronsLeft className="h-4 w-4" />
              <span>收起侧栏</span>
            </>
          )}
        </button>
      </div>
    </aside>
  );
}
