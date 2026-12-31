import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SslTlsSection } from "../components/connection/SslTlsSection";
import { SshTunnelFields } from "../components/connection/SshTunnelFields";
import {
  connectionFormValues,
  type SshTunnelFormValues,
} from "../components/connection/connectionFormState";
import { secretDraft } from "../../../components/connection-editor/secretDraft";
import * as api from "../services/tauriCommands";
import type { ConnectionConfig } from "../types";
import { selectOption } from "../../../test/selectOption";

describe("connection security sections", () => {
  beforeEach(() => {
    if (!window.matchMedia) {
      vi.stubGlobal("matchMedia", () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      }));
    }
  });

  it("SSL 区块由父级状态控制展开并在启用时恢复默认模式", () => {
    function Harness() {
      const [enabled, setEnabled] = useState(false);
      return (
        <SslTlsSection
          enabled={enabled}
          databaseBrand="PostgreSQL"
          values={connectionFormValues({ ssl_mode: "off" } as ConnectionConfig)}
          errors={{}}
          onEnabledChange={setEnabled}
          onChange={vi.fn()}
        />
      );
    }

    render(<Harness />);

    const toggle = screen.getByRole("checkbox", { name: "使用 SSL / TLS" });
    expect(toggle).not.toBeChecked();
    expect(screen.queryByRole("combobox", { name: "SSL 模式" })).toBeNull();

    fireEvent.click(toggle);

    expect(toggle).toBeChecked();
    expect(toggle).toHaveAttribute("aria-controls", "ssl-configuration");
    expect(
      screen.getByRole("combobox", { name: "SSL 模式" })
    ).toBeInTheDocument();
    expect(
      screen.getByText("加密连接（系统信任库 + 校验主机名）")
    ).toBeInTheDocument();
    expect(
      screen.getByText("SSL / TLS 配置（PostgreSQL）")
    ).toBeInTheDocument();
  });

  function renderSshFields(initial: Partial<SshTunnelFormValues> = {}) {
    let current: SshTunnelFormValues | undefined;
    function Harness() {
      const [values, setValues] = useState<SshTunnelFormValues>({
        terminalSshConnectionId: "",
        sshHost: "",
        sshPort: "22",
        sshUsername: "",
        sshPassword: secretDraft(),
        sshKeyPath: "",
        ...initial,
      });
      current = values;
      return (
        <SshTunnelFields
          values={values}
          errors={{}}
          onChange={(patch) => setValues((prev) => ({ ...prev, ...patch }))}
        />
      );
    }
    render(<Harness />);
    return () => current;
  }

  it("SSH 字段的修改写回父级状态", () => {
    const getValues = renderSshFields();

    expect(screen.getByRole("spinbutton", { name: "SSH 端口" })).toHaveValue(
      22
    );
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 服务器" }), {
      target: { value: "jump.example.com" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 用户名" }), {
      target: { value: "deploy" },
    });
    fireEvent.change(screen.getByLabelText("SSH 密码"), {
      target: { value: "secret" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 私钥路径" }), {
      target: { value: "/keys/id_ed25519" },
    });

    expect(getValues()).toEqual({
      terminalSshConnectionId: "",
      sshHost: "jump.example.com",
      sshPort: "22",
      sshUsername: "deploy",
      sshPassword: { saved: false, cleared: false, value: "secret" },
      sshKeyPath: "/keys/id_ed25519",
    });
  });

  it("展开时才加载终端主机；选中后带入地址并清除手填凭据，可改回手动填写", async () => {
    const listHosts = vi.spyOn(api, "listTerminalSshHosts").mockResolvedValue([
      {
        id: "host-1",
        name: "跳板机",
        host: "10.0.0.8",
        port: 2222,
        username: "ops",
      } as Awaited<ReturnType<typeof api.listTerminalSshHosts>>[number],
    ]);
    const getValues = renderSshFields();
    fireEvent.change(screen.getByLabelText("SSH 密码"), {
      target: { value: "secret" },
    });
    expect(listHosts).not.toHaveBeenCalled();

    const label = "复用终端工作台 SSH 主机（可选）";
    await selectOption(label, "跳板机 (ops@10.0.0.8:2222)");

    expect(listHosts).toHaveBeenCalledTimes(1);
    expect(getValues()).toEqual({
      terminalSshConnectionId: "host-1",
      sshHost: "10.0.0.8",
      sshPort: "2222",
      sshUsername: "ops",
      sshPassword: { saved: false, cleared: true, value: "" },
      sshKeyPath: "",
    });
    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toBeDisabled();
    expect(screen.queryByLabelText("SSH 密码")).toBeNull();

    await selectOption(label, "不复用，手动填写下方 SSH 连接信息");
    expect(getValues()?.terminalSshConnectionId).toBe("");
    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toBeEnabled();
  });

  it("没有终端主机时只提示列表为空", async () => {
    vi.spyOn(api, "listTerminalSshHosts").mockResolvedValue([]);
    renderSshFields();
    fireEvent.keyDown(
      screen.getByRole("combobox", { name: "复用终端工作台 SSH 主机（可选）" }),
      { key: "ArrowDown" }
    );

    expect(
      await screen.findByText("没有可复用的终端 SSH 主机")
    ).toBeInTheDocument();
    expect(screen.queryByText(/终端工作台未能启动/)).toBeNull();
  });

  it("终端主机列表读取失败时说明原因并保留绑定，重新读取成功后恢复", async () => {
    const reason =
      "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。";
    vi.spyOn(api, "listTerminalSshHosts")
      .mockRejectedValueOnce(reason)
      .mockResolvedValueOnce([]);
    const getValues = renderSshFields({
      terminalSshConnectionId: "host-1",
      sshHost: "10.0.0.8",
      sshPort: "2222",
      sshUsername: "ops",
    });

    expect(
      await screen.findByText(`${reason}当前绑定的 SSH 主机会保留。`)
    ).toBeInTheDocument();
    const trigger = screen.getByRole("combobox", {
      name: "复用终端工作台 SSH 主机（可选）",
    });
    expect(trigger).toHaveTextContent("ops@10.0.0.8:2222");
    expect(getValues()).toMatchObject({
      terminalSshConnectionId: "host-1",
      sshHost: "10.0.0.8",
    });

    fireEvent.click(screen.getByRole("button", { name: "刷新主机列表" }));
    await waitFor(() => expect(screen.queryByText(new RegExp(reason))).toBeNull());
    expect(getValues()?.terminalSshConnectionId).toBe("host-1");
  });
});
