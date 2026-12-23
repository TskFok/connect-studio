// @vitest-environment jsdom
import { createRef } from "react";
import { readFileSync } from "node:fs";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { DbWorkspace, type DbWorkspaceHandle } from "./DbWorkspace";
import { useConnectionStore } from "./stores/connectionStore";
import { useDatabaseStore } from "./stores/databaseStore";
import { useThemeStore } from "./stores/themeStore";

vi.mock("./services/tauriCommands", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./services/tauriCommands")>();
  return {
    ...actual,
    listSavedConnections: vi.fn().mockResolvedValue([
      {
        id: "db-1",
        database_type: "mysql",
        name: "prod-orders",
        host: "10.0.0.10",
        port: 3306,
        username: "admin",
      },
    ]),
    listConnectionGroups: vi.fn().mockResolvedValue([]),
    listTerminalSshHosts: vi.fn().mockResolvedValue([]),
    getRuntimeInfo: vi.fn().mockResolvedValue({ os: "macos", arch: "aarch64" }),
    getTableColumnSettings: vi.fn().mockResolvedValue(null),
  };
});

describe("DbWorkspace Connect Studio 宿主集成", () => {
  const host = document.documentElement;
  const previousTheme = host.getAttribute("data-theme");
  const hostStyle = document.createElement("style");

  beforeAll(() => {
    hostStyle.textContent = readFileSync("src/styles/tokens.css", "utf8");
    document.head.append(hostStyle);
  });

  afterAll(() => {
    hostStyle.remove();
    if (previousTheme === null) {
      host.removeAttribute("data-theme");
    } else {
      host.setAttribute("data-theme", previousTheme);
    }
  });

  beforeEach(() => {
    host.dataset.theme = "dark";
    useConnectionStore.setState({
      activeConnection: null,
      activeConnections: {},
      activeConnId: null,
      savedConnections: [],
      connectionGroups: [],
      showConnectionForm: false,
      editingConnection: null,
      loading: false,
      error: null,
    });
    useDatabaseStore.getState().reset();
    useThemeStore.setState({ mode: "dark" });
  });

  it("挂载后加载真实已保存连接并通过 onConnectionsChange 同步给宿主", async () => {
    const onConnectionsChange = vi.fn();

    render(
      <DbWorkspace
        active={true}
        theme="dark"
        onConnectionsChange={onConnectionsChange}
      />,
    );

    await waitFor(() => {
      expect(onConnectionsChange).toHaveBeenCalledWith(
        expect.arrayContaining([
          expect.objectContaining({ id: "db-1", name: "prod-orders" }),
        ]),
      );
    });
    expect(document.querySelector(".db-workspace-root")).not.toBeNull();
    expect(document.querySelector(".db-icon-rail")).toBeNull();
    expect(document.querySelector('.db-workspace-root [aria-label="对象浏览器"]')).toBeInTheDocument();
    expect(document.querySelector('.db-workspace-root [aria-label="连接管理"]')).toBeInTheDocument();
    expect(document.querySelector(".db-workspace-root .cs-sheet")).toBeInTheDocument();
  });

  it("双向同步深浅色主题，并在非活跃态隔离全局快捷键", async () => {
    const onThemeChange = vi.fn();
    const { rerender } = render(
      <DbWorkspace
        active={false}
        theme="dark"
        onThemeChange={onThemeChange}
      />,
    );

    expect(useThemeStore.getState().mode).toBe("dark");

    // 非活跃态下按 Cmd/Ctrl+N、Cmd/Ctrl+L 不应触发数据库工作台快捷键
    fireEvent.keyDown(window, { key: "n", metaKey: true });
    expect(useConnectionStore.getState().showConnectionForm).toBe(false);
    fireEvent.keyDown(window, { key: "l", metaKey: true });
    expect(onThemeChange).not.toHaveBeenCalled();

    // 宿主切到浅色主题时同步更新内部 store
    host.dataset.theme = "light";
    rerender(
      <DbWorkspace
        active={true}
        theme="light"
        onThemeChange={onThemeChange}
      />,
    );
    await waitFor(() => {
      expect(useThemeStore.getState().mode).toBe("light");
    });

    // 活跃态下按 Cmd/Ctrl+L 触发主题切换并通知宿主
    fireEvent.keyDown(window, { key: "l", metaKey: true });
    expect(onThemeChange).toHaveBeenCalledWith("dark");
  });

  it("通过 imperative handle 响应宿主新建连接与折叠侧边栏指令", async () => {
    host.dataset.theme = "light";
    const ref = createRef<DbWorkspaceHandle>();
    render(<DbWorkspace ref={ref} active={true} theme="light" />);

    expect(document.querySelector(".app-resizable-sider")).not.toBeNull();

    act(() => {
      ref.current?.toggleSidebar();
    });
    expect(document.querySelector(".app-resizable-sider")).toBeNull();

    act(() => {
      ref.current?.openNewConnection();
    });
    expect(useConnectionStore.getState().showConnectionForm).toBe(true);
    expect(await screen.findByText("连接名称")).toBeInTheDocument();
  });

  it("已连接但未选库时，空状态按钮打开命令面板", async () => {
    render(<DbWorkspace active={true} theme="dark" />);
    act(() => {
      const connection = {
        connId: "conn-1",
        config: { name: "prod-orders", host: "10.0.0.10", port: 3306, username: "admin" },
      };
      useConnectionStore.setState({
        activeConnection: connection,
        activeConnections: { [connection.connId]: connection },
        activeConnId: connection.connId,
      });
    });

    fireEvent.click(await screen.findByRole("button", { name: /^快速搜索对象/ }));
    expect(screen.getByRole("dialog", { name: "命令面板" })).toBeInTheDocument();
  });
});
