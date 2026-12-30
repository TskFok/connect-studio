import { useLayoutEffect, type RefObject } from "react";
import { isEditableElement } from "../utils/dom";
import { isMacPlatform } from "./platform";
import { WORKSPACES } from "./registry";
import type { Shell } from "./shell";
import type { HostDialogHandle } from "./useHostDialog";

const OPEN_LAYERS =
  ".mask.is-on, .modal-overlay, .file-select-overlay, [role='dialog'], [role='alertdialog'], [data-radix-popper-content-wrapper]";

function isInside(target: EventTarget | null, selector: string): boolean {
  return target instanceof Element && Boolean(target.closest(selector));
}

/**
 * 外壳的全部键盘快捷键。监听注册在 document 上，要先于工作台收到按键，才能阻止同一次 Escape 继续传递；
 * 布局阶段早于工作台注册监听的 effect，因此不能改用 useEffect。
 */
export function useGlobalShortcuts(shell: Shell, dialogs: readonly RefObject<HostDialogHandle | null>[]): void {
  useLayoutEffect(() => {
    const isMac = isMacPlatform();
    const openDialog = () => dialogs.find((dialog) => dialog.current?.isOpen())?.current;

    // 捕获阶段先处理宿主原生弹窗，防止关闭后同一次 Escape 继续传给底层工作台。
    const onDialogKeyDown = (event: KeyboardEvent) => {
      const dialog = openDialog();
      if (!dialog || event.key !== "Escape") return;
      event.stopImmediatePropagation();
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      dialog.close();
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (openDialog() || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      const key = event.key.toLowerCase();
      const { current, search } = shell.store.getState();
      const searching = search !== null;
      const inXterm = isInside(event.target, ".xterm");
      const inMonaco = isInside(event.target, ".monaco-editor");
      const { ownsSidebarToggle, ownsCommandPalette, passesCtrlToTerminal } = current.shortcuts ?? {};

      if (event.key === "Escape") {
        // 宿主仅消费自己的遮罩，其余 Escape 留给各工作台的最上层弹窗或编辑器。
        if (searching) {
          event.preventDefault();
          event.stopImmediatePropagation();
          shell.setSearch(null);
        }
        return;
      }

      if ((event.metaKey || event.ctrlKey) && key === "b") {
        if (ownsSidebarToggle) return;
        if (passesCtrlToTerminal) {
          // macOS 上仅 Cmd+B 折叠侧栏，完整放行 Ctrl+B 给 tmux
          if (isMac) {
            if (!event.metaKey || event.ctrlKey) return;
          } else if (inXterm && !event.shiftKey) {
            return;
          }
        }
        event.preventDefault();
        shell.toggleSidebar();
        return;
      }

      if ((event.metaKey || event.ctrlKey) && key === "k") {
        if (searching) {
          event.preventDefault();
          event.stopImmediatePropagation();
          return;
        }
        // 终端聚焦时放行 Ctrl+K；Monaco 内放行复合快捷键；有内置命令面板的工作台自行处理
        if (inXterm && event.ctrlKey && !event.metaKey) return;
        if (inXterm && !isMac) return;
        if (inMonaco) return;
        if (ownsCommandPalette) return;
        event.preventDefault();
        shell.setSearch("");
        return;
      }

      if (
        /^[1-9]$/.test(event.key) &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        !inXterm &&
        !inMonaco &&
        !isEditableElement(event.target) &&
        !document.querySelector(OPEN_LAYERS)
      ) {
        const workspace = WORKSPACES[Number(event.key) - 1];
        if (workspace) shell.select(workspace);
      }
    };

    document.addEventListener("keydown", onDialogKeyDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onDialogKeyDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [shell, dialogs]);
}
