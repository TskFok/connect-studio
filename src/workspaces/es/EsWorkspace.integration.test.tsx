// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { SshProfile } from "./types/connections";
import { ConnectionEditorPanel } from "./components/connections/connection-editor-panel";
import { defaultConnectionForm } from "./lib/connection-form";

describe("Connect Studio · Elasticsearch 与终端 SSH 主机集成", () => {
  it("连接表单展示终端工作台 SSH 主机徽标，支持刷新与跳转终端管理", async () => {
    const onRefresh = vi.fn();
    const onOpenTerminal = vi.fn();
    const onTestSsh = vi.fn();

    const terminalProfile: SshProfile = {
      id: "term-host-2",
      name: "bastion-hz",
      tunnel: {
        host: "10.0.0.9",
        port: 2222,
        username: "admin",
        authMethod: "privateKey",
        privateKeyPath: "",
        terminalSshConnectionId: "term-host-2",
      },
      createdAt: "2026-12-09T00:00:00.000Z",
      updatedAt: "2026-12-09T00:00:00.000Z",
      lastVerifiedAt: "2026-12-09T00:00:00.000Z",
      hostKeyPolicy: "strict",
      trustedHostKeySha256: null,
      source: "terminal",
      terminalAuthType: "key_password",
    };

    render(
      <ConnectionEditorPanel
        mode="create"
        values={{ ...defaultConnectionForm, sshProfileId: "term-host-2" }}
        sshProfiles={[terminalProfile]}
        selectedSshProfile={terminalProfile}
        saving={false}
        incomplete={false}
        testingSshProfileId={null}
        onCreate={vi.fn()}
        onCancel={vi.fn()}
        onSave={vi.fn()}
        onChange={vi.fn()}
        onCreateSsh={vi.fn()}
        onEditSsh={vi.fn()}
        onTestSsh={onTestSsh}
        onDeleteSsh={vi.fn()}
        onRefreshTerminalSsh={onRefresh}
        onOpenTerminalSsh={onOpenTerminal}
      />,
    );

    expect(screen.getByText("终端主机")).toBeInTheDocument();
    expect(screen.getByText(/私钥\+口令认证/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /刷新终端主机/ }));
    expect(onRefresh).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: /管理终端 SSH 主机/ }));
    expect(onOpenTerminal).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "测试 SSH 通道" }));
    await waitFor(() => expect(onTestSsh).toHaveBeenCalledWith(terminalProfile));
  });
});
