import { createRef } from "react";
import { act, render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  TerminalWorkspace,
  type TerminalWorkspaceHandle,
} from "./TerminalWorkspace";
import { useAppStore } from "./store";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === "list_connection_summaries") return [];
    if (cmd === "list_groups") return [];
    if (cmd === "ssh_host_key_pending") return [];
    return undefined;
  }),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => undefined),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
  save: vi.fn(),
  confirm: vi.fn(),
}));

describe("TerminalWorkspace 宿主集成", () => {
  beforeEach(() => {
    useAppStore.setState({
      workspaceActive: true,
      sidebarCollapsed: false,
      theme: "light",
      connections: [],
      groups: [],
      sessions: [],
      activeSessionId: null,
      openTerminalCount: 0,
    });
  });

  it("默认进入连接管理视图，并响应 active、theme、sidebar 与徽标计数同步", async () => {
    const onBadgeCountChange = vi.fn();
    const onThemeChange = vi.fn();
    const ref = createRef<TerminalWorkspaceHandle>();

    const { rerender, container } = render(
      <TerminalWorkspace
        ref={ref}
        active={false}
        theme="light"
        onBadgeCountChange={onBadgeCountChange}
        onThemeChange={onThemeChange}
      />,
    );

    expect(useAppStore.getState().workspaceActive).toBe(false);
    expect(container.querySelector(".terminal-workspace-root")).not.toBeNull();

    // 默认子导航存在且连接管理处于激活态
    await waitFor(() => {
      const navLinks = [...container.querySelectorAll("aside a")];
      expect(navLinks.map((a) => a.textContent?.trim())).toEqual([
        "连接管理",
        "文件传输",
        "终端",
        "设置",
        "诊断日志",
      ]);
      expect(navLinks[0]?.getAttribute("aria-current")).toBe("page");
    });

    // 宿主切换工作台与主题
    rerender(
      <TerminalWorkspace
        ref={ref}
        active={true}
        theme="dark"
        onBadgeCountChange={onBadgeCountChange}
        onThemeChange={onThemeChange}
      />,
    );

    expect(useAppStore.getState().workspaceActive).toBe(true);
    expect(useAppStore.getState().theme).toBe("dark");
    expect(onThemeChange).not.toHaveBeenCalled();

    // 终端内部设置修改主题应反向通知宿主
    act(() => {
      useAppStore.getState().setTheme("light");
    });
    expect(onThemeChange).toHaveBeenCalledWith("light");

    // 控制器折叠侧栏
    act(() => {
      ref.current?.toggleSidebar();
    });
    expect(useAppStore.getState().sidebarCollapsed).toBe(true);

    // 徽标优先展示已打开的终端标签数，否则展示连接总数
    act(() => {
      useAppStore.setState({
        connections: [
          {
            id: "c1",
            name: "bastion",
            host: "10.0.0.1",
            port: 22,
            username: "root",
            authType: "password",
            groupId: null,
            keepaliveIntervalSecs: 30,
            keepaliveMax: 3,
            isImportant: false,
            createdAt: 1,
            updatedAt: 1,
            sortOrder: 0,
          },
        ],
      });
    });
    expect(onBadgeCountChange).toHaveBeenLastCalledWith(1);

    act(() => {
      useAppStore.getState().setOpenTerminalCount(3);
    });
    expect(onBadgeCountChange).toHaveBeenLastCalledWith(3);
  });
});
