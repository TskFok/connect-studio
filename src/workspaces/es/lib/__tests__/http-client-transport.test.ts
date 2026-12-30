import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionProfile } from "../../types/connections";
import { parseConsoleRequest } from "../console-parser";
const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock, Channel: class {} }));
import { executeConsoleRequest, executeAdminOperation, fetchConnectionSearchMetadata, fetchClusterOverview, testConnection } from "../http-client";
import { savedConnectionInput } from "../connection-form";
import { sendEsRequest } from "../tauri";
import { buildResponseSnapshot } from "../response-snapshot";

const connection: ConnectionProfile = {
  id: "transport", name: "测试", baseUrl: "http://localhost:9200/prefix", username: "test",
  auth: { type: "basic" }, tls: { mode: "default" }, environment: "dev", readonly: false,
  insecureTls: false, sshProfileId: null, createdAt: "", updatedAt: "", lastUsedAt: "", secret: "saved",
};
const viaSsh = { ...connection, sshProfileId: "ssh-1" };
const response = { ok: true, status: 200, statusText: "OK", bodyText: "{}" };
beforeEach(() => { invokeMock.mockReset().mockResolvedValue(response); });

describe("native response modes", () => {
  it("请求只携带连接 ID 和路径，不携带地址与凭据", async () => {
    await executeConsoleRequest(connection, parseConsoleRequest("GET /_cluster/health"));
    expect(invokeMock).toHaveBeenCalledExactlyOnceWith("send_es_request", { input: {
      connectionId: "transport", requestId: expect.any(String), method: "GET", path: "/_cluster/health",
      bodyText: "", contentType: null, readMode: "preview", previewBytes: 256 * 1024,
    } }, undefined);
  });

  it("sends Console preview limits and preserves native size and truncation", async () => {
    invokeMock.mockResolvedValue({ ...response, totalBytes: 100000, truncated: true });
    const snapshot = await executeConsoleRequest(connection, parseConsoleRequest("GET /"), { responsePreviewBytes: 32768 });
    expect(invokeMock.mock.calls[0][1].input).toMatchObject({ readMode: "preview", previewBytes: 32768 });
    expect(snapshot).toMatchObject({ sizeBytes: 100000, truncated: true, bodyPreview: "{}", isJson: false, prettyPreview: undefined });
  });

  it("keeps legacy snapshot compatibility", async () => {
    const snapshot = await executeConsoleRequest(connection, parseConsoleRequest("GET /"));
    expect(snapshot).toMatchObject({ sizeBytes: 2, truncated: false, isJson: true });
    const native = buildResponseSnapshot({ ...response, durationMs: 0, executedAt: "", totalBytes: 10 });
    expect(native).toMatchObject({ sizeBytes: 10, truncated: true, prettyPreview: undefined });
  });

  it("keeps metadata, status and administration in full mode", async () => {
    invokeMock.mockImplementation(async (_command, { input }) => ({ ...response, bodyText: input.path.startsWith("/_cat/indices") ? "[]" : '{"cluster_name":"fixture","version":{"number":"8.0.0"}}' }));
    await fetchConnectionSearchMetadata(connection);
    await fetchClusterOverview(connection);
    await executeAdminOperation(connection, { method: "GET", path: "/", bodyText: "" } as any);
    expect(invokeMock.mock.calls.length).toBeGreaterThan(4);
    for (const [, args] of invokeMock.mock.calls) expect(args.input.readMode).toBe("full");
  });

  it("Rust 拒绝请求时作为失败响应展示原因", async () => {
    invokeMock.mockRejectedValue("该连接是只读连接，已阻止会修改数据的请求。");
    await expect(executeConsoleRequest(connection, parseConsoleRequest("GET /"))).resolves.toMatchObject({
      ok: false, status: 0, errorMessage: "该连接是只读连接，已阻止会修改数据的请求。",
    });
  });

  it("propagates SSH abort once and rejects without a failed/success snapshot", async () => {
    invokeMock.mockImplementation((command) => command === "send_es_request" ? new Promise(() => {}) : Promise.resolve());
    const controller = new AbortController();
    const pending = executeConsoleRequest(viaSsh, parseConsoleRequest("GET /"), { signal: controller.signal });
    const assertion = expect(pending).rejects.toMatchObject({ name: "AbortError" });
    controller.abort(); controller.abort();
    await assertion;
    expect(invokeMock.mock.calls.filter(([command]) => command === "cancel_ssh_http_request")).toEqual([
      ["cancel_ssh_http_request", { requestId: invokeMock.mock.calls[0][1].input.requestId }, undefined],
    ]);
  });

  it("does not invoke an already aborted SSH request", async () => {
    const controller = new AbortController(); controller.abort();
    await expect(sendEsRequest({} as any, controller.signal)).rejects.toMatchObject({ name: "AbortError" });
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("测试连接", () => {
  const input = savedConnectionInput(connection);

  it("已保存的连接沿用凭据，根接口不可用时依次改用其他只读接口", async () => {
    invokeMock.mockResolvedValueOnce({ ...response, ok: false, status: 403, statusText: "Forbidden" })
      .mockResolvedValueOnce({ ...response, bodyText: '{"cluster_name":"fixture","status":"green"}' });
    await expect(testConnection(input)).resolves.toMatchObject({ ok: true });
    expect(input.secret).toEqual({ action: "keep" });
    expect(invokeMock.mock.calls).toEqual([
      ["probe_es_connection", { input, probe: "root" }, undefined],
      ["probe_es_connection", { input, probe: "health" }, undefined],
    ]);
  });

  it("设置有误时直接给出 Rust 返回的原因", async () => {
    invokeMock.mockRejectedValue("此连接关联的 SSH 主机不可用，请在连接页检查配置。");
    await expect(testConnection(input)).rejects.toBe("此连接关联的 SSH 主机不可用，请在连接页检查配置。");
    expect(invokeMock).toHaveBeenCalledOnce();
  });
});

it("uses native byte counts even when charset decoding expands the text", () => {
  const snapshot = buildResponseSnapshot({ ...response, bodyText: "é", durationMs: 0, executedAt: "", totalBytes: 1, truncated: false });
  expect(snapshot.sizeBytes).toBe(1);
  expect(snapshot.truncated).toBe(false);
});
