// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { getSshTunnelForProfile } from "./lib/connection-security";
import { executeConsoleRequest } from "./lib/http-client";
import type { ConnectionProfile, SshProfile } from "./types/connections";
import { ConnectionEditorPanel } from "./components/connections/connection-editor-panel";
import { defaultConnectionForm } from "./lib/connection-form";

const tauriMocks = vi.hoisted(() => ({
  executeEsHttpRequest: vi.fn(),
  executeSshHttpRequest: vi.fn(),
  executeTerminalSshHttpRequest: vi.fn(),
}));

vi.mock("./lib/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./lib/tauri")>();
  return {
    ...actual,
    executeEsHttpRequest: tauriMocks.executeEsHttpRequest,
    executeSshHttpRequest: tauriMocks.executeSshHttpRequest,
    executeTerminalSshHttpRequest: tauriMocks.executeTerminalSshHttpRequest,
  };
});

describe("Connect Studio · Elasticsearch 与终端 SSH 主机集成", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("终端 SSH 主机经过 getSshTunnelForProfile 后携带 terminalSshConnectionId，并路由至 executeTerminalSshHttpRequest", async () => {
    tauriMocks.executeTerminalSshHttpRequest.mockResolvedValue({
      ok: true,
      status: 200,
      statusText: "OK",
      bodyText: JSON.stringify({ status: "green" }),
      totalBytes: 18,
      truncated: false,
      diagnostics: [],
    });

    const terminalProfile: SshProfile = {
      id: "term-host-1",
      name: "prod-bastion",
      tunnel: {
        host: "10.0.0.5",
        port: 22,
        username: "ops",
        authMethod: "privateKey",
        privateKeyPath: "",
        hostKeyPolicy: "strict",
        trustedHostKeySha256: null,
        terminalSshConnectionId: "term-host-1",
      },
      createdAt: "2026-12-09T00:00:00.000Z",
      updatedAt: "2026-12-09T00:00:00.000Z",
      lastVerifiedAt: "2026-12-09T00:00:00.000Z",
      hostKeyPolicy: "strict",
      trustedHostKeySha256: null,
      source: "terminal",
      terminalAuthType: "key_password",
    };

    const tunnel = getSshTunnelForProfile(terminalProfile);
    expect(tunnel?.terminalSshConnectionId).toBe("term-host-1");

    const connection: ConnectionProfile = {
      id: "es-1",
      name: "prod-es",
      baseUrl: "https://10.0.3.40:9200",
      username: "elastic",
      auth: { type: "basic" },
      tls: { mode: "default" },
      environment: "prod",
      readonly: false,
      insecureTls: false,
      sshProfileId: "term-host-1",
      createdAt: "2026-12-09T00:00:00.000Z",
      updatedAt: "2026-12-09T00:00:00.000Z",
      lastUsedAt: "2026-12-09T00:00:00.000Z",
    };

    const snapshot = await executeConsoleRequest(
      connection,
      { password: "secret", sshSecret: null },
      {
        method: "GET",
        path: "/_cluster/health",
        bodyText: "",
        bodyJson: null,
        bodyKind: "empty",
        contentType: null,
      },
      tunnel,
    );

    expect(snapshot.ok).toBe(true);
    expect(tauriMocks.executeTerminalSshHttpRequest).toHaveBeenCalledTimes(1);
    expect(tauriMocks.executeTerminalSshHttpRequest).toHaveBeenCalledWith(
      expect.objectContaining({
        terminalSshConnectionId: "term-host-1",
        url: "https://10.0.3.40:9200/_cluster/health",
        method: "GET",
      }),
      undefined,
    );
    expect(tauriMocks.executeSshHttpRequest).not.toHaveBeenCalled();
  });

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
