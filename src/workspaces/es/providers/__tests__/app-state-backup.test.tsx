/** @vitest-environment jsdom */
import { act, renderHook, waitFor } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionProfile } from "../../types/connections";

const { readStorage, writeStorage, loadConnections, saveKey, fetchMetadata, fetchTargets } = vi.hoisted(() => ({
  readStorage: vi.fn(), writeStorage: vi.fn(), loadConnections: vi.fn(),
  saveKey: vi.fn(), fetchMetadata: vi.fn(), fetchTargets: vi.fn(),
}));
vi.mock("../../lib/storage", async (original) => ({
  ...await original<typeof import("../../lib/storage")>(), readAppStorage: readStorage, writeAppStorage: writeStorage,
}));
vi.mock("../../lib/tauri", () => ({ loadEsConnections: loadConnections, getAiApiKeyStatus: async () => "none", saveAiApiKey: saveKey }));
vi.mock("../../lib/http-client", async (original) => ({
  ...await original<typeof import("../../lib/http-client")>(),
  fetchConnectionSearchMetadata: fetchMetadata, fetchTargetMappingFields: fetchTargets,
}));
import { createDefaultDraft, createEmptyStorage } from "../../lib/storage";
import { AppStateProvider, useAppState } from "../app-state";
import { EsHostProvider } from "../workspace-context";

const connection = (id: string): ConnectionProfile => ({
  id, name: id, baseUrl: "https://example.invalid", username: "", auth: { type: "basic" },
  tls: { mode: "default" }, environment: "dev", readonly: false, insecureTls: false,
  sshProfileId: null, createdAt: "2026-01-01", updatedAt: "2026-01-01", lastUsedAt: "2026-01-01",
});
function stored(id: string, content: string) {
  const state = createEmptyStorage();
  state.connections = [connection(id)];
  state.currentConnectionId = id;
  state.drafts = { [id]: { ...createDefaultDraft(id), content } };
  return state;
}
const saved = { connections: [], sshProfiles: [], secretsAvailable: true };

beforeEach(() => {
  vi.clearAllMocks();
  host = { ...host, active: true };
  loadConnections.mockResolvedValue(saved);
  readStorage.mockResolvedValue(stored("a", "GET /a"));
  writeStorage.mockResolvedValue(undefined);
});
afterEach(() => { vi.restoreAllMocks(); });

const onConnectionsChange = vi.fn();
let host = { active: true, theme: "light" as const, onConnectionsChange };
function wrapper({ children }: PropsWithChildren) {
  return <EsHostProvider value={host}><AppStateProvider>{children}</AppStateProvider></EsHostProvider>;
}
async function openState() {
  const hook = renderHook(() => useAppState(), { wrapper });
  await waitFor(() => expect(hook.result.current.ready).toBe(true));
  await act(async () => { await hook.result.current.flushAppState(); });
  writeStorage.mockClear();
  return hook;
}

describe("备份与导入期间的状态", () => {
  it("备份前写入未保存的草稿，备份期间的修改在恢复后写入", async () => {
    const hook = await openState();
    act(() => hook.result.current.updateDraft("a", (draft) => ({ ...draft, content: "GET /备份前" })));
    let resume!: () => void;
    await act(async () => { resume = await hook.result.current.flushBackupState(); });
    expect(writeStorage).toHaveBeenCalledOnce();
    expect(writeStorage.mock.calls[0][0].drafts.a.content).toBe("GET /备份前");

    act(() => hook.result.current.updateDraft("a", (draft) => ({ ...draft, content: "GET /备份中" })));
    await act(async () => { await hook.result.current.flushAppState(); });
    expect(writeStorage).toHaveBeenCalledOnce();

    act(() => resume());
    await act(async () => { await hook.result.current.flushAppState(); });
    expect(writeStorage).toHaveBeenCalledTimes(2);
    expect(writeStorage.mock.calls[1][0].drafts.a.content).toBe("GET /备份中");
  });

  it("导入后显示磁盘上的新数据，且不会把它再写回磁盘", async () => {
    const hook = await openState();
    let resume!: () => void;
    await act(async () => { resume = await hook.result.current.flushBackupState(); });
    readStorage.mockResolvedValue(stored("b", "GET /b"));
    await act(async () => { await hook.result.current.reloadBackupState(); });
    expect(hook.result.current.currentConnection?.id).toBe("b");
    expect(hook.result.current.currentDraft?.content).toBe("GET /b");
    expect(onConnectionsChange.mock.lastCall?.[0]).toEqual([expect.objectContaining({ id: "b" })]);

    act(() => resume());
    await act(async () => { await hook.result.current.flushAppState(); });
    expect(writeStorage).not.toHaveBeenCalled();
  });

  it("读到数据前不上报连接，备份等待读取完成", async () => {
    let finishLoad!: () => void;
    loadConnections.mockReturnValue(new Promise((resolve) => { finishLoad = () => resolve(saved); }));
    const hook = renderHook(() => useAppState(), { wrapper });
    const flushed = vi.fn();
    void hook.result.current.flushBackupState().then(flushed);
    await act(async () => { await Promise.resolve(); });
    expect(onConnectionsChange).not.toHaveBeenCalled();
    expect(flushed).not.toHaveBeenCalled();

    await act(async () => { finishLoad(); });
    await waitFor(() => expect(flushed).toHaveBeenCalledOnce());
    expect(onConnectionsChange.mock.calls[0][0]).toEqual([expect.objectContaining({ id: "a" })]);
  });

  it("读取失败后拒绝备份", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    loadConnections.mockRejectedValue(new Error("无法读取"));
    const hook = renderHook(() => useAppState(), { wrapper });
    await waitFor(() => expect(hook.result.current.ready).toBe(true));
    await expect(hook.result.current.flushBackupState()).rejects.toThrow("Elasticsearch 本地数据尚未就绪。");
    expect(writeStorage).not.toHaveBeenCalled();
  });

  it("AI 设置保存失败不影响之后的备份", async () => {
    const hook = await openState();
    saveKey.mockRejectedValue(new Error("钥匙串已锁定"));
    await act(async () => {
      await expect(hook.result.current.saveAiSettings({
        settings: hook.result.current.aiSettings, apiKey: "test-key", clearApiKey: false,
      })).rejects.toThrow("钥匙串已锁定");
    });
    await act(async () => { await expect(hook.result.current.flushBackupState()).resolves.toBeTypeOf("function"); });
  });

  it("导入前发出的索引与字段请求不会写入导入后的状态", async () => {
    const hook = await openState();
    let finishNames!: (value: unknown) => void;
    let finishFields!: (value: unknown) => void;
    fetchTargets.mockReturnValue(new Promise((resolve) => { finishFields = resolve; }));
    fetchMetadata.mockReturnValue(new Promise((resolve) => { finishNames = resolve; }));
    let fields!: Promise<unknown>;
    let names!: Promise<unknown>;
    act(() => {
      names = hook.result.current.refreshSearchMetadata(connection("a"));
      fields = hook.result.current.ensureTargetFields(connection("a"), ["旧索引"]);
    });
    await act(async () => { await hook.result.current.reloadBackupState(); });
    await act(async () => {
      finishNames({ indices: ["旧索引"], aliases: [], fields: [] });
      finishFields({ requestedNames: ["旧索引"], fieldsByIndex: { 旧索引: ["旧字段"] } });
      await Promise.all([names, fields]);
    });
    expect(hook.result.current.searchMetadataByConnection).toEqual({});
  });
});

it("切到其他工作台再切回，草稿与连接保持不变", async () => {
  const hook = await openState();
  act(() => hook.result.current.updateDraft("a", (draft) => ({ ...draft, content: "GET /未保存" })));
  for (const active of [false, true]) {
    host = { ...host, active };
    hook.rerender();
  }
  expect(hook.result.current.currentDraft?.content).toBe("GET /未保存");
  expect(hook.result.current.currentConnection?.id).toBe("a");
  expect(readStorage).toHaveBeenCalledOnce();
});
