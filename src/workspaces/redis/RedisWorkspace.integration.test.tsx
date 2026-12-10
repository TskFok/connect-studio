// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  isTauri: () => true,
}));

import { RedisWorkspace } from "./RedisWorkspace";

describe("RedisWorkspace Connect Studio integration", () => {
  beforeEach(() => {
    invokeMock.mockReset();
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
    const { container, rerender } = render(
      <RedisWorkspace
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

    // Inactive workspace must not capture Ctrl/Cmd+K
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(screen.queryByRole("dialog", { name: "快捷键与操作" })).toBeNull();

    // Activating workspace & switching theme to dark
    rerender(
      <RedisWorkspace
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
});
