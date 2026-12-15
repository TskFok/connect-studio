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
        "flex h-full min-h-0 shrink-0 flex-col bg-transparent transition-[width] duration-300 ease-in-out motion-reduce:transition-none",
        collapsed ? "w-[68px]" : "w-[220px]"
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
              <ChevronsLeft className="h-4 w-4" />
              <span>收起侧栏</span>
            </>
          )}
        </button>
      </div>
    </aside>
  );
}
