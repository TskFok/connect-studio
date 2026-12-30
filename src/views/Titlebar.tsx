import type { MouseEvent } from "react";
import { isMacPlatform } from "./platform";
import { WORKSPACES } from "./registry";
import { useShell, useShellState } from "./shell";
import { ShellIcon } from "./ShellIcon";
import type { EnvironmentSummary, WorkspaceDefinition } from "./workspace";

/** 没有环境概念的工作台显示的环境按钮。 */
const DEFAULT_ENVIRONMENT: EnvironmentSummary = { label: "prod", title: "当前环境：prod" };

interface TitlebarProps {
  onOpenIntro: (opener: HTMLElement) => void;
  onOpenBackup: (opener: HTMLElement) => void;
}

export function Titlebar({ onOpenIntro, onOpenBackup }: TitlebarProps) {
  const shell = useShell();
  const shortcut = isMacPlatform() ? "⌘K" : "Ctrl K";
  const openWith = (open: (opener: HTMLElement) => void) =>
    (event: MouseEvent<HTMLButtonElement>) => open(event.currentTarget);
  // data-tauri-drag-region 必须是空字符串：空值只有元素自身可拖动，deep 包含子元素。
  return (
    <header className="app-titlebar" data-tauri-drag-region="">
      <div className="tb-left" data-tauri-drag-region="">
        <button type="button" className="icon-btn" id="sidebarToggleBtn" aria-label="切换侧边栏" title="切换侧边栏 (⌘B)" onClick={shell.toggleSidebar}>
          <ShellIcon name="sidebar" />
        </button>
        <div className="tb-brand" title="Connect Studio" data-tauri-drag-region="deep">
          <span className="tb-mark"><ShellIcon name="db" /></span>
          <span className="tb-name">Connect Studio</span>
        </div>
      </div>
      <div className="tb-center" data-tauri-drag-region="">
        <nav className="ws-segment cs-segmented" id="wsNav" aria-label="工作台切换">
          {WORKSPACES.map((workspace, index) => (
            <WorkspaceButton key={workspace.id} workspace={workspace} shortcut={index + 1} />
          ))}
        </nav>
      </div>
      <div className="tb-right" data-tauri-drag-region="">
        <button type="button" className="tb-capsule" id="cmdBtn" aria-label="全局搜索" aria-controls="palMask" title={`全局搜索 (${shortcut})`} onClick={() => shell.setSearch("")}>
          <ShellIcon name="search" />
          <kbd>{shortcut}</kbd>
        </button>
        <EnvironmentButton />
        <button type="button" className="icon-btn" id="introBtn" title="功能介绍" aria-label="功能介绍" onClick={openWith(onOpenIntro)}>
          <ShellIcon name="info" />
        </button>
        <button type="button" className="icon-btn" id="backupBtn" title="整体导入 / 导出" aria-label="整体导入 / 导出" onClick={openWith(onOpenBackup)}>
          <ShellIcon name="backup" />
        </button>
        <ThemeButton />
      </div>
    </header>
  );
}

function WorkspaceButton({ workspace, shortcut }: { workspace: WorkspaceDefinition; shortcut: number }) {
  const { id, label } = workspace;
  const shell = useShell();
  const isOn = useShellState((state) => state.current === workspace);
  const count = useShellState((state) => state.counts[id] ?? 0);
  // 停用的工作台仍可点击，便于随时查看原因。
  const unavailable = useShellState((state) => state.slots[id].status === "unavailable");
  const name = /[a-z]$/i.test(label) ? `${label} 工作台` : `${label}工作台`;
  return (
    <button
      type="button"
      data-ws={id}
      className={isOn ? "is-on" : undefined}
      aria-current={isOn ? "page" : undefined}
      title={unavailable ? `${label}工作台未能启动，点击查看原因` : `${name} (${shortcut})`}
      data-unavailable={unavailable ? "" : undefined}
      onClick={() => shell.select(workspace)}
    >
      <span className="dot ws-dot" aria-hidden="true" />
      <span className="ws-lbl">{label}</span>
      <span className="ws-count" data-empty={count === 0 ? "" : undefined}>{count}</span>
    </button>
  );
}

function EnvironmentButton() {
  const shell = useShell();
  const { label, title } = useShellState(({ current, environments }) =>
    environments[current.id] ?? current.environment ?? DEFAULT_ENVIRONMENT);
  return (
    <button type="button" className="tb-capsule" id="envBtn" title={title} onClick={shell.openEnvironment}>
      <span className="dot ok" aria-hidden="true" />
      <b>{label}</b>
    </button>
  );
}

function ThemeButton() {
  const shell = useShell();
  const isDark = useShellState((state) => state.theme === "dark");
  return (
    <button
      type="button"
      className="icon-btn"
      id="themeBtn"
      title={isDark ? "切换为浅色主题" : "切换为深色主题"}
      aria-label="切换主题"
      onClick={() => shell.setTheme(isDark ? "light" : "dark")}
    >
      <ShellIcon name={isDark ? "sun" : "moon"} />
    </button>
  );
}
