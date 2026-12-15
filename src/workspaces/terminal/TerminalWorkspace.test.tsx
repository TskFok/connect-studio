import { createRef } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
    window.localStorage.clear();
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

  it("连接列表页侧边栏支持拖拽调宽、双击恢复默认并在折叠后保留宽度", async () => {
    const ref = createRef<TerminalWorkspaceHandle>();
    const { container } = render(
      <TerminalWorkspace ref={ref} active={true} theme="light" />,
    );

    const aside = container.querySelector("aside") as HTMLElement;
    const resizer = await screen.findByRole("separator", {
      name: /拖动调整侧边栏宽度/,
    });

    expect(aside.style.width).toBe("220px");
    expect(resizer).toHaveClass("cs-side-resizer", "terminal-sidebar-resizer");

    fireEvent.mouseDown(resizer, { button: 0, clientX: 220 });
    expect(resizer).toHaveClass("is-dragging");
    expect(aside.className).toContain("transition-none");

    fireEvent.mouseMove(window, { clientX: 310 });
    fireEvent.mouseUp(window, { clientX: 310 });

    expect(resizer).not.toHaveClass("is-dragging");
    expect(aside.style.width).toBe("310px");
    expect(resizer).toHaveAttribute("aria-valuenow", "310");
    expect(window.localStorage.getItem("cs.terminal.sidebar-width")).toBe("310");

    // 折叠侧栏时隐藏拖拽条并切回 68px，展开后保留调宽后的宽度
    act(() => {
      ref.current?.toggleSidebar();
    });
    expect(aside.style.width).toBe("68px");
    expect(
      screen.queryByRole("separator", { name: /拖动调整侧边栏宽度/ }),
    ).toBeNull();

    act(() => {
      ref.current?.toggleSidebar();
    });
    expect(aside.style.width).toBe("310px");

    const restoredResizer = screen.getByRole("separator", {
      name: /拖动调整侧边栏宽度/,
    });
    fireEvent.doubleClick(restoredResizer);
    expect(aside.style.width).toBe("220px");
    expect(window.localStorage.getItem("cs.terminal.sidebar-width")).toBe("220");
  });

  it("新建 SSH 连接时以内嵌统一表单页打开，并可切换认证方式与返回连接列表", async () => {
    const { container } = render(
      <TerminalWorkspace active={true} theme="light" />,
    );

    const newButtons = await screen.findAllByRole("button", { name: "新建连接" });
    fireEvent.click(newButtons[0]);

    expect(container.querySelector(".cs-conn-editor")).not.toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("heading", { level: 2, name: "新建连接" })).toBeInTheDocument();
    expect(screen.getByText("新建模式")).toBeInTheDocument();
    expect(screen.getByLabelText("连接名称")).toBeInTheDocument();
    expect(screen.getByLabelText("主机地址")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "密钥认证" }));
    expect(screen.getByLabelText("私钥路径")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "返回连接列表" }));
    expect(container.querySelector(".cs-conn-editor")).toBeNull();
    expect(screen.getByRole("heading", { name: "SSH 连接管理" })).toBeInTheDocument();
  });
});
