// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

type CspMap = Record<string, string>;

const tauriConfig = JSON.parse(
  readFileSync(
    new URL("../../../../src-tauri/tauri.conf.json", import.meta.url),
    "utf8",
  ),
) as {
  app: {
    security: {
      csp: CspMap | null;
      devCsp?: CspMap | null;
      assetProtocol?: { enable?: boolean; scope?: string[] };
    };
  };
};

function assertDirectiveMap(value: unknown, label: string): CspMap {
  expect(value, `${label} 必须是对象`).toBeTruthy();
  expect(value, label).toBeTypeOf("object");
  expect(Array.isArray(value), `${label} 不能是数组`).toBe(false);
  return value as CspMap;
}

function tokens(directive: string | undefined, label: string): string[] {
  if (typeof directive !== "string") {
    throw new Error(`${label} 必须是字符串`);
  }
  return directive.split(/\s+/).filter(Boolean);
}

describe("tauri CSP（终端 + 接口统一安全策略）", () => {
  const security = tauriConfig.app.security;
  const csp = assertDirectiveMap(security.csp, "app.security.csp");
  const devCsp = assertDirectiveMap(security.devCsp, "app.security.devCsp");
  const scriptSrc = tokens(csp["script-src"], "csp.script-src");
  const styleSrc = tokens(csp["style-src"], "csp.style-src");
  const imgSrc = tokens(csp["img-src"], "csp.img-src");
  const connectSrc = tokens(csp["connect-src"], "csp.connect-src");
  const devScriptSrc = tokens(devCsp["script-src"], "devCsp.script-src");
  const devConnectSrc = tokens(devCsp["connect-src"], "devCsp.connect-src");

  it("csp 与 devCsp 均为对象且不为 null，并启用 assetProtocol", () => {
    expect(csp).toEqual(expect.any(Object));
    expect(devCsp).toEqual(expect.any(Object));
    expect(security.assetProtocol?.enable).toBe(true);
  });

  it("生产 script-src 仅为本地脚本，不含 eval、内联脚本或远程 http(s)", () => {
    expect(scriptSrc).toContain("'self'");
    expect(scriptSrc).not.toContain("'unsafe-eval'");
    expect(scriptSrc).not.toContain("'unsafe-inline'");
    expect(
      scriptSrc.filter((token) => token.startsWith("http:") || token.startsWith("https:")),
    ).toEqual([]);
  });

  it("生产 style-src 允许内联样式与本地样式", () => {
    expect(styleSrc).toContain("'unsafe-inline'");
    expect(styleSrc).toContain("'self'");
  });

  it("生产 img-src 覆盖 asset 协议与 Windows asset.localhost", () => {
    expect(imgSrc).toContain("asset:");
    expect(imgSrc).toContain("http://asset.localhost");
    expect(imgSrc).toContain("https://asset.localhost");
  });

  it("生产 connect-src 仅服务 Tauri IPC", () => {
    expect(connectSrc).toContain("ipc:");
    expect(connectSrc).toContain("http://ipc.localhost");
  });

  it("生产禁止插件对象、外站 frame 与表单提交，并允许本地/blob Worker（Monaco）", () => {
    expect(csp["object-src"]).toBe("'none'");
    expect(csp["frame-src"]).toBe("'self'");
    expect(csp["frame-ancestors"]).toBe("'none'");
    expect(csp["form-action"]).toBe("'none'");
    expect(tokens(csp["worker-src"], "csp.worker-src")).toEqual(
      expect.arrayContaining(["'self'", "blob:"]),
    );
    expect(tokens(csp["child-src"], "csp.child-src")).toEqual(
      expect.arrayContaining(["'self'", "blob:"]),
    );
  });

  it("devCsp.script-src 允许 Vite HMR 所需的 eval 与本机开发源", () => {
    expect(devScriptSrc).toContain("'unsafe-eval'");
    expect(devScriptSrc).toContain("http://localhost:1420");
  });

  it("devCsp.connect-src 允许本机 HTTP 与 WebSocket HMR", () => {
    expect(devConnectSrc).toContain("ws://localhost:1420");
    expect(devConnectSrc).toContain("ws://localhost:1421");
  });
});
