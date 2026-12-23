// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  isTauri: () => true,
}));

import { RedisWorkspace, type RedisWorkspaceHandle } from "./RedisWorkspace";

describe("RedisWorkspace Connect Studio integration", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    window.localStorage.clear();
    document.documentElement.dataset.theme = "light";
  });

  it("syncs connections, preserves host document theme, and isolates ShortcutPalette when inactive", async () => {
    const profile = {
      id: "redis-1",
      name: "prod-cache",
      host: "10.0.0.10",
      port: 6379,
      username: null,
      database: 0,
      has_password: false,
      tls: false,
      verify_server_cert: true,
      ca_certificate_name: null,
      client_certificate_name: null,
      has_ca_certificate: false,
      has_client_certificate: false,
    };

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_connections") return [profile];
      if (cmd === "list_connection_tags") return {};
      if (cmd === "list_bulk_tasks") return [];
      if (cmd === "list_connection_summaries") return [];
      if (cmd === "open_connection") return { server_version: "8.0.0" };
      if (cmd === "scan_all_keys" || cmd === "get_database_overview") return [];
      if (cmd === "get_module_capabilities") {
        return {
          modules: [],
          json_supported: false,
          json_version: null,
          search_supported: false,
          search_version: null,
          array_supported: false,
          vector_set_supported: false,
        };
      }
      if (cmd === "get_app_settings") {
        return {
          theme: "dark",
          result_format: "json",
          scan_count: 100,
          continue_on_error: false,
        };
      }
      return null;
    });

    const onConnectionsChange = vi.fn();
    const ref = createRef<RedisWorkspaceHandle>();
    const { container, rerender } = render(
      <RedisWorkspace
        ref={ref}
        active={false}
        theme="light"
        onConnectionsChange={onConnectionsChange}
      />,
    );

    await waitFor(() => {
      expect(onConnectionsChange).toHaveBeenCalledWith([profile]);
    });

    // Host document theme must never be overwritten by RedisWorkspace internal settings
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(container.querySelector(".redis-workspace-root")?.classList.contains("theme-light")).toBe(true);
    const homeSidebar = screen.getByRole("complementary", { name: "产品侧边栏" });
    expect(within(homeSidebar).getByRole("button", { name: "连接管理" })).toHaveAttribute("aria-current", "page");
    expect(within(homeSidebar).getByRole("button", { name: "Query Library" })).toBeInTheDocument();
    expect(within(homeSidebar).getByRole("button", { name: "设置" })).toBeInTheDocument();
    expect(within(homeSidebar).getByRole("button", { name: "打开连接 prod-cache" })).toBeInTheDocument();
    expect(container.querySelector(".app-main.cs-sheet [aria-label='连接操作']")).toBeInTheDocument();

    // Sidebar toggle works on the connection list page as well
    act(() => ref.current?.toggleSidebar());
    expect(homeSidebar).toHaveAttribute("inert");
    act(() => ref.current?.toggleSidebar());
    expect(homeSidebar).not.toHaveAttribute("inert");

    // Inactive workspace must not capture Ctrl/Cmd+K
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(screen.queryByRole("dialog", { name: "快捷键与操作" })).toBeNull();

    // Activating workspace & switching theme to dark
    rerender(
      <RedisWorkspace
        ref={ref}
        active={true}
        theme="dark"
        onConnectionsChange={onConnectionsChange}
      />,
    );
    expect(container.querySelector(".redis-workspace-root")?.classList.contains("theme-dark")).toBe(true);
    expect(container.querySelector(".redis-workspace-root")).toHaveAttribute("data-theme", "dark");
    expect(document.documentElement).toHaveAttribute("data-theme", "light");

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(await screen.findByRole("dialog", { name: "快捷键与操作" })).toBeInTheDocument();

    fireEvent.keyDown(screen.getByRole("combobox", { name: "搜索操作" }), { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    const sidebar = await screen.findByRole("complementary", { name: "产品侧边栏" });
    const core = within(sidebar).getByRole("group", { name: "核心工作区" });
    const tools = within(sidebar).getByRole("group", { name: "实例与工具" });
    expect(within(core).getByRole("button", { name: "Browser" })).toHaveAttribute("aria-current", "page");
    expect(within(core).getByRole("button", { name: "CLI" })).toBeInTheDocument();
    expect(within(tools).getByRole("button", { name: "Database" })).toBeInTheDocument();
    expect(within(sidebar).getByText("prod-cache")).toBeInTheDocument();
    expect(container.querySelector(".app-main.cs-sheet")).toBeInTheDocument();

    act(() => ref.current?.toggleSidebar());
    expect(sidebar).toHaveAttribute("inert");
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const collapsedPalette = await screen.findByRole("dialog", { name: "快捷键与操作" });
    expect(sidebar).not.toContainElement(collapsedPalette);
    expect(within(collapsedPalette).getByRole("combobox")).toHaveFocus();
  });

  it("uses maintained Terminal SSH hosts when enabling SSH tunnel in Connect Studio", async () => {
    const savedCalls: unknown[] = [];
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_connections") return [];
      if (cmd === "list_connection_tags") return {};
      if (cmd === "list_bulk_tasks") return [];
      if (cmd === "get_app_settings") {
        return {
          theme: "light",
          result_format: "json",
          scan_count: 100,
          continue_on_error: false,
        };
      }
      if (cmd === "list_connection_summaries") {
        return [
          {
            id: "term-bastion-1",
            name: "prod-bastion",
            host: "10.0.0.5",
            port: 2222,
            username: "ops",
            authType: "key",
            createdAt: 1700000000,
            updatedAt: 1700000000,
          },
        ];
      }
      if (cmd === "save_connection") {
        savedCalls.push(args?.input);
        return (args?.input as { profile: unknown }).profile;
      }
      return null;
    });

    const onOpenTerminalSsh = vi.fn();
    render(
      <RedisWorkspace
        active={true}
        theme="dark"
        onOpenTerminalSsh={onOpenTerminalSsh}
      />,
    );

    const newBtn = await screen.findByRole("button", { name: "新增连接" });
    fireEvent.click(newBtn);

    fireEvent.change(screen.getByLabelText("连接名称"), { target: { value: "tunnel-redis" } });
    fireEvent.click(screen.getByLabelText("启用 SSH 隧道"));

    const select = await screen.findByLabelText("终端 SSH 主机");
    fireEvent.click(select);
    expect(screen.getByRole("listbox")).toHaveAttribute("data-theme", "dark");
    fireEvent.keyDown(select, { key: "Escape" });
    fireEvent.change(select, { target: { value: "term-bastion-1" } });

    expect(screen.getByText(/已绑定主机：prod-bastion/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "前往终端管理" }));
    expect(onOpenTerminalSsh).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => {
      expect(savedCalls).toHaveLength(1);
    });

    const savedInput = savedCalls[0] as {
      profile: { ssh?: { terminal_ssh_connection_id?: string; host: string; port: number } };
    };
    expect(savedInput.profile.ssh?.terminal_ssh_connection_id).toBe("term-bastion-1");
    expect(savedInput.profile.ssh?.host).toBe("10.0.0.5");
    expect(savedInput.profile.ssh?.port).toBe(2222);
  });

  describe("终端 SSH 主机列表", () => {
    const reason = "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。";
    const boundProfile = {
      id: "redis-1",
      name: "tunnel-redis",
      host: "10.0.0.10",
      port: 6379,
      username: null,
      database: 0,
      has_password: false,
      tls: false,
      verify_server_cert: true,
      ca_certificate_name: null,
      client_certificate_name: null,
      has_ca_certificate: false,
      has_client_certificate: false,
      ssh: {
        terminal_ssh_connection_id: "term-bastion-1",
        host: "10.0.0.5",
        port: 2222,
        username: "ops",
        auth_method: "private_key",
        has_password: false,
        has_private_key: false,
        has_passphrase: false,
        has_identity_file: false,
        has_known_hosts_file: false,
      },
    };

    function mockWorkspace(listHosts: () => unknown[], savedInputs: unknown[] = []) {
      invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === "list_connections") return [boundProfile];
        if (cmd === "list_connection_tags") return {};
        if (cmd === "list_bulk_tasks") return [];
        if (cmd === "list_connection_summaries") return listHosts();
        if (cmd === "get_app_settings") {
          return { theme: "light", result_format: "json", scan_count: 100, continue_on_error: false };
        }
        if (cmd === "save_connection") {
          savedInputs.push(args?.input);
          return (args?.input as { profile: unknown }).profile;
        }
        return null;
      });
    }

    it("确实没有主机时引导创建", async () => {
      mockWorkspace(() => []);
      render(<RedisWorkspace active={true} theme="light" />);
      fireEvent.click(await screen.findByRole("button", { name: "新增连接" }));
      fireEvent.click(screen.getByLabelText("启用 SSH 隧道"));

      expect(await screen.findByText(/终端工作台尚未配置 SSH 主机/)).toBeInTheDocument();
      expect(screen.getByText("暂无可用终端 SSH 主机")).toBeInTheDocument();
      expect(screen.queryByText(/终端工作台未能启动/)).not.toBeInTheDocument();
    });

    it("读取失败时说明原因，保存后仍保留原绑定", async () => {
      const savedInputs: unknown[] = [];
      mockWorkspace(() => { throw reason; }, savedInputs);
      render(<RedisWorkspace active={true} theme="light" />);
      fireEvent.click(await screen.findByRole("button", { name: /编辑/ }));

      expect(await screen.findByText(`${reason}当前绑定的 SSH 主机会保留。`)).toBeInTheDocument();
      expect(screen.queryByText(/未在列表中找到/)).not.toBeInTheDocument();
      expect(screen.queryByText(/尚未配置 SSH 主机/)).not.toBeInTheDocument();
      expect(screen.getByLabelText("终端 SSH 主机")).toHaveTextContent("ops@10.0.0.5:2222");

      fireEvent.click(screen.getByRole("button", { name: "保存" }));
      await waitFor(() => expect(savedInputs).toHaveLength(1));
      expect(savedInputs[0]).toMatchObject({
        profile: { ssh: { terminal_ssh_connection_id: "term-bastion-1", host: "10.0.0.5", port: 2222, username: "ops" } },
      });
    });
  });

  it("supports dragging the sidebar resizer on the connection list page and persisting width", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_connections") return [];
      if (cmd === "list_connection_tags") return {};
      if (cmd === "list_bulk_tasks") return [];
      if (cmd === "list_connection_summaries") return [];
      if (cmd === "get_app_settings") {
        return {
          theme: "light",
          result_format: "json",
          scan_count: 100,
          continue_on_error: false,
        };
      }
      return null;
    });

    const ref = createRef<RedisWorkspaceHandle>();
    const { container } = render(
      <RedisWorkspace ref={ref} active={true} theme="light" />,
    );

    const resizer = await screen.findByRole("separator", {
      name: /拖动调整侧边栏宽度/,
    });
    const appShell = container.querySelector(".app-shell") as HTMLElement;

    expect(resizer).toHaveClass("cs-side-resizer", "redis-sidebar-resizer");
    expect(appShell.style.getPropertyValue("--redis-sidebar-width")).toBe("224px");

    fireEvent.mouseDown(resizer, { button: 0, clientX: 224 });
    expect(resizer).toHaveClass("is-dragging");
    expect(appShell).toHaveClass("app-shell-sidebar-resizing");

    fireEvent.mouseMove(window, { clientX: 320 });
    fireEvent.mouseUp(window, { clientX: 320 });

    expect(resizer).not.toHaveClass("is-dragging");
    expect(appShell.style.getPropertyValue("--redis-sidebar-width")).toBe("320px");
    expect(resizer).toHaveAttribute("aria-valuenow", "320");
    expect(window.localStorage.getItem("cs.redis.sidebar-width")).toBe("320");

    // Double-click restores default width
    fireEvent.doubleClick(resizer);
    expect(appShell.style.getPropertyValue("--redis-sidebar-width")).toBe("224px");
    expect(window.localStorage.getItem("cs.redis.sidebar-width")).toBe("224");

    // Collapsing hides resizer from assistive technology and blocks drag
    act(() => ref.current?.toggleSidebar());
    expect(resizer).toHaveAttribute("aria-hidden", "true");
    fireEvent.mouseDown(resizer, { button: 0, clientX: 224 });
    expect(resizer).not.toHaveClass("is-dragging");
  });
});
