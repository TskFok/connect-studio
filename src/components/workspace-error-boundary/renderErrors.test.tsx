import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { renderErrorHandlers, reportWorkspaceError } from "./renderErrors";
import { ErrorScopeContext, ScopedErrorBoundary } from "./ScopedErrorBoundary";
import { WorkspaceErrorBoundary } from "./WorkspaceErrorBoundary";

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

/** 与外壳中工作台的位置相同的嵌套方式。 */
const renderIn = (workspace: string, children: ReactNode) => render(
  <ErrorScopeContext.Provider value={workspace}>
    <WorkspaceErrorBoundary>{children}</WorkspaceErrorBoundary>
  </ErrorScopeContext.Provider>,
  { onCaughtError: renderErrorHandlers.onCaughtError },
);

describe("工作台的渲染错误", () => {
  let errorSpy: MockInstance<typeof console.error>;

  beforeEach(() => {
    shouldThrow = true;
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => {
    cleanup();
    errorSpy.mockRestore();
  });

  it("渲染报错时展示回退界面而非白屏，并通过统一函数脱敏上报", () => {
    renderIn("终端", <Flaky />);
    expect(screen.getByRole("alert")).toHaveTextContent("终端工作台遇到了错误");
    const calls = errorSpy.mock.calls.filter(([tag]) => tag === "[终端 渲染错误]");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toMatchObject({ workspace: "终端", kind: "caught" });
    expect(JSON.stringify(calls[0][1])).not.toContain("hunter2");
  });

  it("点击重试后重新渲染工作台", () => {
    const { container } = renderIn("Redis", <Flaky />);
    shouldThrow = false;
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(container).toHaveTextContent(/^ok$/);
  });

  it("内层边界捕获的错误同样标明工作台，已自行上报的边界跳过", () => {
    const tags = () => errorSpy.mock.calls.map(([tag]) => tag).filter((tag) => String(tag).endsWith("渲染错误]"));
    const first = renderIn("Elasticsearch", <InnerBoundary><Flaky /></InnerBoundary>);
    expect(first.container).toHaveTextContent(/^inner fallback$/);
    expect(tags()).toEqual(["[Elasticsearch 渲染错误]"]);

    const second = renderIn("Elasticsearch", <SelfReportingBoundary><Flaky /></SelfReportingBoundary>);
    expect(second.container).toHaveTextContent(/^inner fallback$/);
    expect(tags()).toHaveLength(1);
  });

  it("抛出无法转为文字的值时仍显示回退界面", () => {
    const Broken = () => { throw Object.create(null); };
    renderIn("接口", <Broken />);
    expect(screen.getByRole("alert")).toHaveTextContent("接口工作台遇到了错误");
  });
});

/** 直接继承 Component 的边界不带所属工作台，所有工作台共用一个 React root，日志会无法归属。 */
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
