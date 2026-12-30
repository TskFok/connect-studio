import type { PaletteItem, WorkspaceId } from "../types";
import { $$, $req } from "../utils/dom";

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/* ---------- 跨工作台快捷命令面板（⌘K） ---------- */

export interface CommandPaletteController {
  open: () => void;
  close: () => void;
  /** 更新一个工作台可搜索的连接。 */
  setItems: (workspace: WorkspaceId, items: PaletteItem[]) => void;
}

export function initCommandPalette(opts: {
  /** 可搜索的工作台，决定结果的排列顺序。 */
  workspaces: readonly WorkspaceId[];
  onSelect: (workspace: WorkspaceId, connectionId: string) => void;
}): CommandPaletteController {
  const palMask = $req("#palMask");
  const palInput = $req<HTMLInputElement>("#palInput");
  const palList = $req("#palList");
  const itemsByWorkspace = new Map<WorkspaceId, PaletteItem[]>();

  function renderPal(kw: string): void {
    const k = kw.trim().toLowerCase();
    const list = opts.workspaces
      .flatMap((workspace) => itemsByWorkspace.get(workspace) ?? [])
      .filter((i) => !k || i.name.toLowerCase().includes(k) || i.hint.toLowerCase().includes(k));
    if (!list.length) {
      palList.innerHTML = '<div class="pal-empty">没有匹配项</div>';
      return;
    }
    let html = "";
    let last = "";
    list.forEach((i) => {
      if (i.group !== last) {
        html += `<div class="pal-sec">${escapeHtml(i.group)}</div>`;
        last = i.group;
      }
      html += `<div class="pal-item" data-workspace="${i.workspace}" data-connection-id="${escapeHtml(i.connectionId)}">${escapeHtml(i.name)}<span class="hint">${escapeHtml(i.hint)}</span></div>`;
    });
    palList.innerHTML = html;
    $$<HTMLElement>("#palList .pal-item").forEach((el, index) => {
      el.addEventListener("click", () => {
        close();
        opts.onSelect(list[index].workspace, list[index].connectionId);
      });
    });
  }

  function open(): void {
    palMask.classList.add("is-on");
    renderPal("");
    palInput.value = "";
    setTimeout(() => palInput.focus(), 30);
  }

  function close(): void {
    palMask.classList.remove("is-on");
  }

  function setItems(workspace: WorkspaceId, items: PaletteItem[]): void {
    itemsByWorkspace.set(workspace, items);
    if (palMask.classList.contains("is-on")) renderPal(palInput.value);
  }

  palInput.addEventListener("input", () => renderPal(palInput.value));
  palMask.addEventListener("click", (e: MouseEvent) => {
    if ((e.target as HTMLElement | null)?.id === "palMask") close();
  });

  return { open, close, setItems };
}
