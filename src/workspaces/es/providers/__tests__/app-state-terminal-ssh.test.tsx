/** @vitest-environment jsdom */
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const { listHosts, writeStorage } = vi.hoisted(() => ({ listHosts: vi.fn(), writeStorage: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true, invoke: vi.fn(), Channel: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onCloseRequested: vi.fn().mockResolvedValue(vi.fn()) }),
}));
vi.mock("../../lib/storage", async (importOriginal) => {
  const storage = await importOriginal<typeof import("../../lib/storage")>();
  return {
    ...storage,
    readAppStorage: async () => ({
      ...storage.createEmptyStorage(),
      connections: [{
        id: "es-1", name: "内网集群", baseUrl: "http://10.0.0.12:9200", username: "elastic",
        auth: { type: "basic" }, tls: { mode: "default" }, environment: "dev", readonly: false,
        insecureTls: false, sshProfileId: "term-1",
        createdAt: "2026-01-01", updatedAt: "2026-01-01", lastUsedAt: "2026-01-01",
      }],
    }),
    writeAppStorage: writeStorage,
  };
});
vi.mock("../../lib/tauri", () => ({
  listTerminalSshHosts: listHosts,
  loadEsConnections: async () => ({ connections: [], sshProfiles: [], secretsAvailable: true }),
  getAiApiKeyStatus: async () => "none",
}));

import { AppStateProvider, useAppState } from "../app-state";

const REASON = "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。";

beforeEach(() => {
  vi.clearAllMocks();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  writeStorage.mockResolvedValue(undefined);
});

async function openState() {
  const hook = renderHook(() => useAppState(), { wrapper: AppStateProvider });
  await waitFor(() => expect(hook.result.current.ready).toBe(true));
  return hook;
}

it("终端主机列表读取失败时给出原因并保留连接绑定，恢复后清除", async () => {
  listHosts.mockRejectedValue(REASON);
  const { result } = await openState();
  await waitFor(() => expect(result.current.terminalSshError).toBe(REASON));
  expect(result.current.sshProfiles).toEqual([]);
  expect(result.current.connections[0]?.sshProfileId).toBe("term-1");
  expect(writeStorage.mock.calls.every(([state]) => state.connections[0].sshProfileId === "term-1")).toBe(true);

  listHosts.mockResolvedValue([]);
  await act(async () => expect(await result.current.refreshTerminalSshHosts()).toBeNull());
  expect(result.current.terminalSshError).toBeNull();
});

it("确实没有终端主机时不报告错误，非预期异常不暴露技术细节", async () => {
  listHosts.mockResolvedValue([]);
  const { result } = await openState();
  expect(result.current.sshProfiles).toEqual([]);
  expect(result.current.terminalSshError).toBeNull();

  listHosts.mockRejectedValue(new Error("state not managed for field `db`"));
  await act(async () => {
    expect(await result.current.refreshTerminalSshHosts()).toBe("读取终端 SSH 主机列表失败，请稍后重试。");
  });
});
