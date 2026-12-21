import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Connections } from "./Connections";
import { useAppStore, type ConnectionInfo, type ConnectionSummary } from "@terminal/store";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

const bastionSummary: ConnectionSummary = {
  id: "bastion-1",
  name: "生产堡垒机",
  host: "jump.example.com",
  port: 2222,
  username: "ops",
  authType: "key_password",
  groupId: null,
  keepaliveIntervalSecs: 30,
  keepaliveMax: 3,
  isImportant: true,
  createdAt: 1,
  updatedAt: 1,
  sortOrder: 0,
};

const bastionDetail: ConnectionInfo = {
  ...bastionSummary,
  password: "saved-account-password",
  privateKey: "~/.ssh/id_ed25519",
  privateKeyPassphrase: "saved-key-passphrase",
};

function createMemoryStorage(): Storage {
  const store = new Map<string, string>();
  return {
    get length() {
      return store.size;
    },
    clear() {
      store.clear();
    },
    getItem(key: string) {
      return store.has(key) ? store.get(key)! : null;
    },
    key(index: number) {
      return [...store.keys()][index] ?? null;
    },
    removeItem(key: string) {
      store.delete(key);
    },
    setItem(key: string, value: string) {
      store.set(key, String(value));
    },
  };
}

function renderConnections() {
  return render(
    <MemoryRouter initialEntries={["/connections"]}>
      <Connections />
    </MemoryRouter>,
  );
}

async function openBastionEditor() {
  renderConnections();
  const editButton = await screen.findByRole("button", { name: /更多操作 生产堡垒机/ });
  fireEvent.pointerDown(editButton);
  fireEvent.click(editButton);
  const editItem = await screen.findByRole("menuitem", { name: "编辑" });
  fireEvent.click(editItem);
  await screen.findByRole("heading", { level: 2, name: "编辑连接" });
}

describe("Connections 测试连接（堡垒机免弹窗直通）", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    Object.defineProperty(window, "localStorage", {
      value: createMemoryStorage(),
      configurable: true,
      writable: true,
    });
    useAppStore.setState({
      workspaceActive: true,
      sidebarCollapsed: false,
      theme: "light",
      connections: [bastionSummary],
      groups: [],
      sessions: [],
      activeSessionId: null,
      openTerminalCount: 0,
    });
  });

  it("编辑已保存的堡垒机连接并点击测试连接时，保留已保存密码与私钥口令且不弹出交互框直接通过", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "list_connection_summaries") return [bastionSummary];
      if (cmd === "list_groups") return [];
      if (cmd === "get_connection") return bastionDetail;
      if (cmd === "ssh_host_key_status") return { hasRecord: true, recordCount: 1, algorithms: ["ssh-ed25519"] };
      if (cmd === "test_connection") {
        return "连接成功（服务器需要额外验证，如二次验证码）";
      }
      return undefined;
    });

    await openBastionEditor();

    fireEvent.click(screen.getByRole("button", { name: "测试连接" }));

    await screen.findByText("连接成功（服务器需要额外验证，如二次验证码）");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("button", { name: "测试连接" })).not.toBeDisabled();

    const testCall = invokeMock.mock.calls.find(([cmd]) => cmd === "test_connection");
    expect(testCall).toBeDefined();
    const request = (testCall?.[1] as { request: Record<string, unknown> }).request;
    expect(request).toMatchObject({
      host: "jump.example.com",
      port: 2222,
      username: "ops",
      authType: "key_password",
      password: "saved-account-password",
      privateKey: "~/.ssh/id_ed25519",
      privateKeyPassphrase: "saved-key-passphrase",
    });
    expect(typeof request.sessionId).toBe("string");
    expect((request.sessionId as string).length).toBeGreaterThan(0);
  });

  it("测试进行中关闭编辑页时，会通知后端取消测试并解除测试中状态", async () => {
    let rejectTest!: (reason: string) => void;
    let capturedSessionId = "";

    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_connection_summaries") return [bastionSummary];
      if (cmd === "list_groups") return [];
      if (cmd === "get_connection") return bastionDetail;
      if (cmd === "ssh_host_key_status") return { hasRecord: true, recordCount: 1, algorithms: ["ssh-ed25519"] };
      if (cmd === "test_connection") {
        capturedSessionId = (args?.request as { sessionId: string }).sessionId;
        return new Promise<string>((_resolve, reject) => {
          rejectTest = reject;
        });
      }
      if (cmd === "ssh_auth_cancel") {
        return undefined;
      }
      return undefined;
    });

    await openBastionEditor();
    fireEvent.click(screen.getByRole("button", { name: "测试连接" }));

    await waitFor(() => {
      expect(capturedSessionId).not.toBe("");
    });

    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("ssh_auth_cancel", {
        sessionId: capturedSessionId,
      }, undefined);
    });

    act(() => {
      rejectTest("认证已取消");
    });

    const moreButton = await screen.findByRole("button", { name: /更多操作 生产堡垒机/ });
    fireEvent.pointerDown(moreButton);
    fireEvent.click(moreButton);
    fireEvent.click(await screen.findByRole("menuitem", { name: "编辑" }));
    await screen.findByRole("heading", { level: 2, name: "编辑连接" });
    expect(screen.getByRole("button", { name: "测试连接" })).not.toBeDisabled();
  });
});
