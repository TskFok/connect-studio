import { useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SslTlsSection } from "../components/connection/SslTlsSection";
import { SshTunnelFields } from "../components/connection/SshTunnelFields";
import {
  connectionFormValues,
  type SshTunnelFormValues,
} from "../components/connection/connectionFormState";
import * as api from "../services/tauriCommands";
import type { ConnectionConfig } from "../types";
import { selectOption } from "./selectOption";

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

  function renderSshFields() {
    let current: SshTunnelFormValues | undefined;
    function Harness() {
      const [values, setValues] = useState<SshTunnelFormValues>({
        terminalSshConnectionId: "",
        sshHost: "",
        sshPort: "22",
        sshUsername: "",
        sshPassword: "",
        sshKeyPath: "",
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
      sshPassword: "secret",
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
      sshPassword: "",
      sshKeyPath: "",
    });
    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toBeDisabled();
    expect(screen.queryByLabelText("SSH 密码")).toBeNull();

    await selectOption(label, "不复用，手动填写下方 SSH 连接信息");
    expect(getValues()?.terminalSshConnectionId).toBe("");
    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toBeEnabled();
  });
});
