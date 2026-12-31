import { useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useRedisWorkspaceContext } from "../../workspaceContext";
import { Keyboard } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";

const kbdClass = "whitespace-nowrap rounded-sm border border-border px-1.5 py-0.5 font-[inherit] text-[11px] text-muted-foreground";

export interface ShortcutAction {
  id: string;
  label: string;
  description: string;
  shortcut?: { key: string; shift?: boolean; label: string };
  unavailable?: () => string | undefined;
  run: () => void;
}

function composing(event: { isComposing?: boolean; keyCode: number }, active: boolean) {
  return active || event.isComposing || event.keyCode === 229;
}

function editing(target: EventTarget | null) {
  return target instanceof Element && Boolean(target.closest(
    'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="combobox"]',
  ));
}

export default function ShortcutPalette({
  actions,
  showTrigger = true,
  dialogContainer,
}: {
  actions: ShortcutAction[];
  showTrigger?: boolean;
  dialogContainer?: RefObject<HTMLDivElement | null>;
}) {
  const { active: workspaceActive } = useRedisWorkspaceContext();
  const activeRef = useRef(workspaceActive);
  useLayoutEffect(() => { activeRef.current = workspaceActive; }, [workspaceActive]);
  const [opened, setOpened] = useState(false);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const previousFocus = useRef<HTMLElement | null>(null);
  const pendingAction = useRef<string | null>(null);
  const wasOpened = useRef(false);
  const isComposing = useRef(false);
  const currentActions = useRef(actions);
  const baseId = useId();
  const listId = `${baseId}-actions`;

  useLayoutEffect(() => { currentActions.current = actions; }, [actions]);
  const restoreFocus = () => {
    const previous = previousFocus.current;
    if (previous?.isConnected && !previous.matches(":disabled")) previous.focus();
    else trigger.current?.focus();
  };
  const open = () => {
    previousFocus.current = document.activeElement instanceof HTMLElement && document.activeElement !== document.body
      ? document.activeElement : trigger.current;
    pendingAction.current = null;
    setQuery("");
    setSelectedId(null);
    setOpened(true);
  };
  const close = (action?: ShortcutAction) => {
    if (action?.unavailable?.()) return;
    // Closing with the mouse can remove the composing input before it emits
    // compositionend, so do not retain that state after the dialog disappears.
    isComposing.current = false;
    pendingAction.current = action?.id ?? null;
    setOpened(false);
  };

  useLayoutEffect(() => {
    if (opened) input.current?.focus();
    else if (wasOpened.current) {
      const action = currentActions.current.find((item) => item.id === pendingAction.current);
      pendingAction.current = null;
      restoreFocus();
      if (action && !action.unavailable?.()) action.run();
    }
    wasOpened.current = opened;
  }, [opened]);

  useEffect(() => {
    const startComposition = () => { isComposing.current = true; };
    const endComposition = () => { isComposing.current = false; };
    const keydown = (event: KeyboardEvent) => {
      if (!activeRef.current) return;
      if (event.defaultPrevented || event.repeat || event.altKey || composing(event, isComposing.current)) return;
      if (event.ctrlKey === event.metaKey) return;
      // 工作台内有其他弹窗（确认、新增键…）时不响应，避免在弹窗背后切换页面。
      if (!wasOpened.current && (dialogContainer?.current ?? document).querySelector('[role="dialog"]')) return;
      const key = event.key.toLowerCase();
      if (key === "k" && !event.shiftKey) {
        event.preventDefault();
        if (wasOpened.current) close(); else open();
        return;
      }
      if (wasOpened.current || editing(event.target)) return;
      const action = currentActions.current.find((item) => item.shortcut
        && item.shortcut.key === key && Boolean(item.shortcut.shift) === event.shiftKey);
      if (!action || action.unavailable?.()) return;
      event.preventDefault();
      action.run();
    };
    window.addEventListener("keydown", keydown);
    window.addEventListener("compositionstart", startComposition);
    window.addEventListener("compositionend", endComposition);
    return () => {
      window.removeEventListener("keydown", keydown);
      window.removeEventListener("compositionstart", startComposition);
      window.removeEventListener("compositionend", endComposition);
      if (wasOpened.current) restoreFocus();
    };
  }, [dialogContainer]);

  const words = query.trim().toLocaleLowerCase().split(/\s+/u);
  const visible = actions.filter((action) => words.every((word) =>
    `${action.label} ${action.description}`.toLocaleLowerCase().includes(word)));
  const enabled = visible.filter((action) => !action.unavailable?.());
  const selected = enabled.find((action) => action.id === selectedId) ?? enabled[0];
  const optionId = (id: string) => `${baseId}-${id}`;
  useEffect(() => {
    if (opened && selected) document.getElementById(optionId(selected.id))?.scrollIntoView?.({ block: "nearest" });
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 只在选中项变化时滚动
  }, [opened, selected?.id]);

  const overlay = (
    <WorkspaceDialog open={opened} title="快捷键与操作" closeLabel="关闭操作面板" onClose={() => close()}>
      <Input ref={input} size="compact" role="combobox" aria-label="搜索操作"
        aria-controls={listId} aria-expanded="true" aria-autocomplete="list" aria-describedby={`${baseId}-hint`}
        aria-activedescendant={selected ? optionId(selected.id) : undefined}
        value={query} placeholder="搜索工作区或操作…" maxLength={256}
        onChange={(event) => { setQuery(event.target.value); setSelectedId(null); }}
        onKeyDown={(event) => {
          if (composing(event.nativeEvent, isComposing.current) || event.repeat) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            const index = selected ? enabled.indexOf(selected) : 0;
            const next = enabled[(index + (event.key === "ArrowDown" ? 1 : -1) + enabled.length) % enabled.length];
            setSelectedId(next?.id ?? null);
          } else if (event.key === "Enter") {
            event.preventDefault();
            if (selected) close(selected);
          }
        }} />
      <ul id={listId} className="mb-0 mt-3 max-h-[42dvh] list-none overflow-y-auto p-0" role="listbox" aria-label="可用操作">
        {visible.map((action) => {
          const unavailable = action.unavailable?.();
          return <li key={action.id} id={optionId(action.id)} role="option"
            className="flex cursor-pointer items-center justify-between gap-3 rounded-md border border-transparent p-3 aria-disabled:cursor-default aria-disabled:text-muted-foreground aria-disabled:opacity-70 aria-selected:border-primary aria-selected:bg-accent"
            aria-selected={selected?.id === action.id} aria-disabled={Boolean(unavailable)}
            onMouseMove={() => { if (!unavailable) setSelectedId(action.id); }} onClick={() => close(action)}>
            <span className="grid gap-1"><strong>{action.label}</strong><small className="text-xs text-muted-foreground">{unavailable ?? action.description}</small></span>
            {action.shortcut && <kbd className={kbdClass}>{action.shortcut.label}</kbd>}
          </li>;
        })}
      </ul>
      {!visible.length && <p role="status" className="m-0 p-3 text-xs text-muted-foreground">没有匹配的操作。</p>}
      <p id={`${baseId}-hint`} className="mb-2.5 mt-4 text-xs leading-relaxed text-muted-foreground">↑↓ 选择 · Enter 打开 · Esc 关闭。导航与聚焦快捷键在非输入状态使用；Ctrl/Cmd+K 可在输入框内打开面板。输入法组字期间不触发。</p>
      <div className="grid gap-1.5 border-t border-border pt-3 text-xs text-muted-foreground" aria-label="已有工作区快捷键">
        <span>Workbench：<kbd className={kbdClass}>Ctrl/Cmd+Enter</kbd> 执行已输入命令</span>
        <span>CLI：<kbd className={kbdClass}>Enter</kbd> 执行已输入命令</span>
        <span>键过滤 / Search 查询：<kbd className={kbdClass}>Enter</kbd> 查询</span>
      </div>
    </WorkspaceDialog>
  );

  const target = dialogContainer?.current;
  return <>
    {showTrigger && <Button ref={trigger} variant="ghost" size="compact" className="w-full justify-start gap-2 text-muted-foreground max-[1080px]:justify-center max-[1080px]:px-0"
      aria-label="快捷键与操作" aria-haspopup="dialog" aria-expanded={opened}
      aria-keyshortcuts="Control+k Meta+k" title="快捷键与操作 (Ctrl/Cmd+K)" onClick={open}>
      <Keyboard aria-hidden="true" />
      <span className="max-[1080px]:hidden">快捷键与操作</span>
    </Button>}
    {target ? createPortal(overlay, target) : overlay}
  </>;
}
