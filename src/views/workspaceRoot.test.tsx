import { Component, type ReactNode } from "react";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { mountWorkspaceRoot, reportWorkspaceError, type WorkspaceRoot } from "./workspaceRoot";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let shouldThrow = true;

function Flaky() {
  if (shouldThrow) throw new Error("boom password=hunter2");
  return <span>ok</span>;
}

class InnerBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? <span>inner fallback</span> : this.props.children;
  }
}

describe("mountWorkspaceRoot", () => {
  let container: HTMLDivElement;
  let root: WorkspaceRoot | null = null;
  let errorSpy: MockInstance<typeof console.error>;

  beforeEach(() => {
    shouldThrow = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => {
    act(() => root?.unmount());
    root = null;
    container.remove();
    errorSpy.mockRestore();
  });

  it("渲染报错时展示回退界面而非白屏，并通过统一函数脱敏上报", () => {
    root = mountWorkspaceRoot(container, { workspace: "终端" });
    act(() => root!.render(<Flaky />));

    expect(container.querySelector('[role="alert"]')?.textContent).toContain("终端工作台遇到了错误");
    const calls = errorSpy.mock.calls.filter(([tag]) => tag === "[终端 渲染错误]");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toMatchObject({ workspace: "终端", kind: "caught" });
    expect(JSON.stringify(calls[0][1])).not.toContain("hunter2");
  });

  it("点击重试后重新渲染工作台", () => {
    root = mountWorkspaceRoot(container, { workspace: "Redis" });
    act(() => root!.render(<Flaky />));
    shouldThrow = false;

    const retry = Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "重试");
    act(() => retry!.click());

    expect(container.textContent).toBe("ok");
  });

  it("跳过已自行上报的内层边界", () => {
    root = mountWorkspaceRoot(container, {
      workspace: "Elasticsearch",
      isSelfReportingBoundary: (boundary) => boundary instanceof InnerBoundary,
    });
    act(() => root!.render(<InnerBoundary><Flaky /></InnerBoundary>));

    expect(container.textContent).toBe("inner fallback");
    expect(errorSpy.mock.calls.some(([tag]) => tag === "[Elasticsearch 渲染错误]")).toBe(false);
  });
});

describe("reportWorkspaceError", () => {
  it("可恢复错误以警告级别记录", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const report = reportWorkspaceError("接口", "recoverable", "hydration mismatch");
    expect(report).toMatchObject({ workspace: "接口", kind: "recoverable", message: "hydration mismatch" });
    expect(warnSpy).toHaveBeenCalledWith("[接口 渲染错误]", report);
    warnSpy.mockRestore();
  });
});
