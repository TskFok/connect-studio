import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { render } from "../../../test/renderWithQueries";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { EsWorkspace } from "../EsWorkspace";
import { createDefaultDraft, createEmptyStorage } from "../lib/storage";
import type { ConnectionProfile } from "../types/connections";

const { store, savedConnections, editorFailure, toolbarFailure } = vi.hoisted(() => ({
  savedConnections: [] as ConnectionProfile[],
  store: new Map<string, unknown>(),
  editorFailure: { current: false },
  toolbarFailure: { current: false },
}));

vi.mock("@tauri-apps/plugin-store", () => ({
  LazyStore: class {
    async get(key: string) { return store.get(key); }
    async has(key: string) { return store.has(key); }
    async set(key: string, value: unknown) { store.set(key, value); }
    async save() {}
  },
}));

vi.mock("../lib/tauri", () => ({
  loadEsConnections: async () => ({ connections: savedConnections, sshProfiles: [], secretsAvailable: true }),
  getAiApiKeyStatus: async () => "none",
  markEsConnectionUsed: async () => undefined,
}));

vi.mock("../components/console/console-request-toolbar", async (importOriginal) => {
  const original = await importOriginal<typeof import("../components/console/console-request-toolbar")>();
  return {
    ConsoleRequestToolbar: (props: Parameters<typeof original.ConsoleRequestToolbar>[0]) => {
      if (toolbarFailure.current) throw new Error("渲染失败 password=example-password");
      return <original.ConsoleRequestToolbar {...props} />;
    },
  };
});

vi.mock("../components/console/console-editor", () => ({
  ConsoleEditor: ({ value, readOnly }: { value: string; readOnly?: boolean }) => {
    if (editorFailure.current && !readOnly) throw new Error("Monaco 初始化失败 token=example-token");
    return <textarea aria-label={readOnly ? "响应编辑器" : "请求编辑器"} value={value} readOnly />;
  },
}));

const timestamp = "2026-01-01T00:00:00Z";
const connection: ConnectionProfile = {
  id: "conn-1", name: "已保存的 ES", baseUrl: "https://es.example.invalid", username: "elastic",
  auth: { type: "basic" }, tls: { mode: "default" }, environment: "dev",
  readonly: false, insecureTls: false, sshProfileId: null,
  createdAt: timestamp, updatedAt: timestamp, lastUsedAt: timestamp,
};

beforeEach(() => {
  store.clear();
  savedConnections.splice(0, savedConnections.length, connection);
  editorFailure.current = false;
  toolbarFailure.current = false;
  vi.stubGlobal("matchMedia", () => ({
    matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn(),
  }));
  store.set("app-state-v2", { ...createEmptyStorage(), version: 2, connections: [connection] });
  store.set("app-state-hot-v2", {
    drafts: { [connection.id]: { ...createDefaultDraft(connection.id), content: "GET /saved/_search" } },
    currentConnectionId: connection.id,
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function openSavedConnection() {
  render(<EsWorkspace active theme="light" />);
  fireEvent.click(await screen.findByRole("button", { name: "已保存的 ES，打开 Console" }));
}

it("点击已保存的连接后恢复该连接的请求草稿", async () => {
  await openSavedConnection();

  expect(await screen.findByRole("textbox", { name: "请求编辑器" })).toHaveValue("GET /saved/_search");
  expect(screen.queryByText("页面加载失败，请重新打开页面。")).not.toBeInTheDocument();
});

it("仅在打开连接时才读取的损坏草稿使用默认值", async () => {
  store.set("app-state-hot-v2", {
    drafts: { [connection.id]: { content: 123, name: {}, activeSavedRequestId: null } },
    currentConnectionId: connection.id,
  });
  vi.spyOn(console, "error").mockImplementation(() => {});
  await openSavedConnection();

  expect(await screen.findByRole("textbox", { name: "请求编辑器" })).toHaveValue("GET /_cluster/health");
});

it("水合异常旧记录后仍能进入 Console", async () => {
  store.set("app-state-v2", {
    ...createEmptyStorage(), version: 2,
    connections: [connection],
    requests: [{ id: "r1", connectionId: connection.id, name: {}, method: 123, tags: [null, "标签"] }],
    searchMetadata: {
      [connection.id]: {
        connectionId: connection.id, indices: [null, "orders"], fields: 123,
        fieldsByIndex: { orders: ["id"], products: ["name"] },
        fieldsFetchedAtByIndex: { orders: { toString: null, valueOf: null } },
      },
    },
  });
  store.set("app-state-hot-v2", {
    drafts: { [connection.id]: { content: 123, name: {}, activeSavedRequestId: "r1" } },
    currentConnectionId: connection.id,
  });

  await openSavedConnection();

  expect(await screen.findByRole("textbox", { name: "请求编辑器" })).toHaveValue("GET /_cluster/health");
  expect(screen.queryByText("页面加载失败，请重新打开页面。")).not.toBeInTheDocument();
});

it("页面边界记录并展示脱敏错误和路由，重试可恢复", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", new Proxy(navigator, {
    get: (target, key) => key === "clipboard" ? { writeText } : Reflect.get(target, key, target),
  }));
  toolbarFailure.current = true;
  await openSavedConnection();

  const fallback = await screen.findByRole("alert");
  expect(fallback).toHaveTextContent("页面加载失败，请重新打开页面。");
  fireEvent.click(within(fallback).getByText("错误详情"));
  expect(fallback).toHaveTextContent("/console");
  expect(fallback).toHaveTextContent("password=[REDACTED]");
  expect(fallback).not.toHaveTextContent("example-password");
  expect(log.mock.calls.find(([label]) => label === "[ES 页面加载失败]")?.[1]).toEqual(expect.objectContaining({
    pathname: "/console", message: expect.stringContaining("password=[REDACTED]"),
    stack: expect.stringContaining("ConsoleRequestToolbar"),
  }));
  fireEvent.click(within(fallback).getByRole("button", { name: "复制错误摘要" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining("/console")));

  toolbarFailure.current = false;
  fireEvent.click(within(fallback).getByRole("button", { name: "重试加载" }));
  expect(await screen.findByRole("textbox", { name: "请求编辑器" })).toHaveValue("GET /saved/_search");
});

it("编辑器异常时保留工具栏和响应区，并允许独立重试", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  editorFailure.current = true;
  await openSavedConnection();

  const fallback = await screen.findByRole("alert");
  expect(fallback).toHaveTextContent("编辑器加载失败");
  expect(screen.getByText("请求内容")).toBeVisible();
  expect(screen.getByRole("textbox", { name: "响应编辑器" })).toBeVisible();
  expect(screen.queryByText("页面加载失败，请重新打开页面。")).not.toBeInTheDocument();

  editorFailure.current = false;
  fireEvent.click(within(fallback).getByRole("button", { name: "重试加载" }));
  expect(await screen.findByRole("textbox", { name: "请求编辑器" })).toHaveValue("GET /saved/_search");
});

it("记录 Vite 预加载错误的当前路由，并保留导入失败的处理流程", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  await openSavedConnection();
  await screen.findByRole("textbox", { name: "请求编辑器" });

  const event = Object.assign(new Event("vite:preloadError", { cancelable: true }), {
    payload: new Error("Unable to preload CSS for tauri://localhost/assets/editor.css?token=example-token"),
  });
  expect(window.dispatchEvent(event)).toBe(true);
  expect(warn).toHaveBeenCalledWith("[ES vite:preloadError]", expect.objectContaining({
    pathname: "/console",
    message: "Unable to preload CSS for tauri://localhost/assets/editor.css",
  }));
});
