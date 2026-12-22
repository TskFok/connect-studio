import { WorkspaceDialog } from "@/components/ui/workspace-dialog";

interface ShortcutsHelpModalProps {
  open: boolean;
  onClose: () => void;
}

/** 判断当前是否 macOS */
const isMac =
  typeof navigator !== "undefined" && navigator.platform.includes("Mac");
const modKey = isMac ? "⌘" : "Ctrl";

interface ShortcutItem {
  keys: string[];
  description: string;
}

const shortcuts: ShortcutItem[] = [
  { keys: [modKey, "K"], description: "打开命令面板（快速搜索对象或执行 SQL）" },
  { keys: [modKey, "N"], description: "新建连接" },
  { keys: [modKey, "R"], description: "刷新数据" },
  { keys: [modKey, "Shift", "R"], description: "刷新分页（重新统计总行数）" },
  { keys: [modKey, "D"], description: "断开连接" },
  {
    keys: [modKey, "F"],
    description: "搜索表并选中已有内容（详情页返回列表）",
  },
  { keys: [modKey, "L"], description: "切换深色/浅色主题" },
  { keys: [modKey, "Enter"], description: "执行 SQL (在 SQL 编辑器中)" },
  { keys: [modKey, "/"], description: "显示/隐藏快捷键帮助" },
  {
    keys: ["Shift", "点击已打开的表/标签页"],
    description: "关闭该表标签页",
  },
  { keys: ["Esc"], description: "关闭弹窗" },
];

/**
 * 快捷键帮助弹窗
 */
export function ShortcutsHelpModal({ open, onClose }: ShortcutsHelpModalProps) {
  return (
    <WorkspaceDialog
      title="键盘快捷键"
      open={open}
      onClose={onClose}
      panelClassName="max-w-[420px]"
    >
      <ul className="list-none">
        {shortcuts.map((shortcut) => (
          <li
            key={shortcut.description}
            className="flex items-center justify-between gap-3 border-0 border-b border-solid border-border py-2.5 last:border-b-0"
          >
            <span>{shortcut.description}</span>
            <span className="flex shrink-0 items-center gap-1">
              {shortcut.keys.map((key, index) => (
                <span key={key}>
                  {index > 0 && (
                    <span className="mx-0.5 text-[11px] text-muted-foreground">
                      +
                    </span>
                  )}
                  <span className="shortcut-key">{key}</span>
                </span>
              ))}
            </span>
          </li>
        ))}
      </ul>
    </WorkspaceDialog>
  );
}
