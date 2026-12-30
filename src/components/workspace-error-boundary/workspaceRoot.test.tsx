import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { ScopedErrorBoundary } from "./ScopedErrorBoundary";
import { mountWorkspaceRoot, reportWorkspaceError, type WorkspaceRoot } from "./workspaceRoot";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let shouldThrow = true;

function Flaky() {
  if (shouldThrow) throw new Error("boom password=hunter2");
  return <span>ok</span>;
}

class InnerBoundary extends ScopedErrorBoundary<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? <span>inner fallback</span> : this.props.children;
  }
}

class SelfReportingBoundary extends InnerBoundary {
  readonly reportsOwnErrors = true;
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
    root = mountWorkspaceRoot(container, "终端");
    act(() => root!.render(<Flaky />));

    expect(container.querySelector('[role="alert"]')?.textContent).toContain("终端工作台遇到了错误");
    const calls = errorSpy.mock.calls.filter(([tag]) => tag === "[终端 渲染错误]");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toMatchObject({ workspace: "终端", kind: "caught" });
    expect(JSON.stringify(calls[0][1])).not.toContain("hunter2");
  });

  it("点击重试后重新渲染工作台", () => {
    root = mountWorkspaceRoot(container, "Redis");
    act(() => root!.render(<Flaky />));
    shouldThrow = false;

    const retry = Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "重试");
    act(() => retry!.click());

    expect(container.textContent).toBe("ok");
  });

  it("内层边界捕获的错误同样标明工作台，已自行上报的边界跳过", () => {
    const tags = () => errorSpy.mock.calls.map(([tag]) => tag).filter((tag) => String(tag).endsWith("渲染错误]"));
    root = mountWorkspaceRoot(container, "Elasticsearch");
    act(() => root!.render(<InnerBoundary><Flaky /></InnerBoundary>));
    expect(container.textContent).toBe("inner fallback");
    expect(tags()).toEqual(["[Elasticsearch 渲染错误]"]);

    act(() => root!.render(<SelfReportingBoundary><Flaky /></SelfReportingBoundary>));
    expect(container.textContent).toBe("inner fallback");
    expect(tags()).toHaveLength(1);
  });

  it("抛出无法转为文字的值时仍显示回退界面", () => {
    const Broken = () => { throw Object.create(null); };
    root = mountWorkspaceRoot(container, "接口");
    act(() => root!.render(<Broken />));
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("接口工作台遇到了错误");
  });
});

/** 直接继承 Component 的边界不带所属工作台，合并到同一个 React root 后日志无法归属。 */
it("全部错误边界都继承 ScopedErrorBoundary", () => {
  const sources = import.meta.glob<string>(["/src/**/*.{ts,tsx}", "!/src/**/*.test.*"], { query: "?raw", import: "default", eager: true });
  const boundaries = Object.entries(sources).flatMap(([file, source]) =>
    /static getDerivedStateFromError|componentDidCatch\(/.test(source) ? [[file, source] as const] : []);
  expect(boundaries.length).toBeGreaterThan(3);
  for (const [file, source] of boundaries) {
    const classes = source.match(/class \w+[^{]*? extends [\w.]+/g) ?? [];
    expect(classes.filter((name) => /extends (React\.)?(Pure)?Component\b/.test(name)), file).toEqual([]);
    expect(source, file).toContain("extends ScopedErrorBoundary");
  }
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
