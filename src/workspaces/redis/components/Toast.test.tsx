import { StrictMode, useState } from "react";
import { act, fireEvent, render as renderBase, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Toaster } from "@/components/ui/toaster";
import { render } from "../test/render";
import Toast, { REDIS_TOASTER_ID } from "./Toast";
import { useFeedbackState } from "./useFeedbackState";

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
/** 提示异步出现；关闭后等待退场动画结束才移除。 */
const settle = () => { advance(50); advance(250); };

it("成功与失败提示挂在页面布局之外，分别以 status 和 alert 播报", () => {
  render(<main><Toast kind="success" message="已导出 2 个键。" /><Toast kind="error" message="导出失败，请重试。" /></main>);
  settle();
  expect(screen.getByRole("main")).toBeEmptyDOMElement();
  expect(screen.getByRole("status")).toHaveTextContent("已导出 2 个键。");
  expect(screen.getByRole("alert")).toHaveTextContent("导出失败，请重试。");
});

it.each(["success", "error"] as const)("%s 提示显示 3 秒后关闭并通知调用方", (kind) => {
  const onClose = vi.fn();
  render(<Toast kind={kind} message="操作反馈" onClose={onClose} />);
  advance(2900);
  expect(screen.getByText("操作反馈")).toBeInTheDocument();
  expect(onClose).not.toHaveBeenCalled();
  advance(200);
  expect(onClose).toHaveBeenCalledOnce();
  settle();
  expect(screen.queryByText("操作反馈")).not.toBeInTheDocument();
});

it("手动关闭只移除对应提示，且不抢焦点", () => {
  const onClose = vi.fn();
  render(<><button>导出</button><Toast kind="success" message="成功" onClose={onClose} /><Toast kind="error" message="失败" durationMs={null} /></>);
  screen.getByRole("button", { name: "导出" }).focus();
  settle();
  expect(screen.getByRole("button", { name: "导出" })).toHaveFocus();
  const item = screen.getByRole("status").closest("li")!;
  fireEvent.click(item.querySelector<HTMLElement>('[aria-label="关闭提示"]')!);
  settle();
  expect(screen.queryByRole("status")).not.toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent("失败");
  advance(3000);
  expect(onClose).toHaveBeenCalledOnce();
});

it("详细诊断可以保持显示，直到用户手动关闭", () => {
  render(<Toast kind="error" message="连接失败" details={["TCP 连接被拒绝"]} durationMs={null} />);
  advance(10_000);
  expect(screen.getByRole("alert")).toHaveTextContent("TCP 连接被拒绝");
  fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
  settle();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("同文案新操作重置计时，普通重渲染不会延长提示", () => {
  const onClose = vi.fn();
  const first = {};
  const second = {};
  const view = render(<Toast kind="success" message="已复制" resetKey={first} onClose={onClose} />);
  advance(2000);
  view.rerender(<Toast kind="success" message="已复制" resetKey={second} onClose={onClose} />);
  advance(1500);
  expect(screen.getByText("已复制")).toBeInTheDocument();
  expect(onClose).not.toHaveBeenCalled();
  view.rerender(<Toast kind="success" message="已复制" resetKey={second} onClose={onClose} />);
  advance(2000);
  expect(screen.queryByText("已复制")).not.toBeInTheDocument();
  expect(onClose).toHaveBeenCalledOnce();
});

it("关闭后新操作可重新弹出，卸载时收起提示但不通知调用方", () => {
  const onClose = vi.fn();
  // StrictMode 放在最外层才会重复执行挂载副作用，因此不经过测试辅助的外层包装。
  const element = (key: number | null) => <StrictMode>
    {key === null ? null : <Toast kind="error" message="操作失败" resetKey={key} details={["请检查连接"]} onClose={onClose} />}
    <Toaster id={REDIS_TOASTER_ID} theme="light" />
  </StrictMode>;
  const view = renderBase(element(1));
  settle();
  fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
  settle();
  expect(onClose).toHaveBeenCalledOnce();
  view.rerender(element(2));
  settle();
  expect(screen.getByRole("alert")).toHaveTextContent("请检查连接");
  view.rerender(element(null));
  settle();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  expect(onClose).toHaveBeenCalledOnce();
});

it("同一批次重复关闭只通知调用方一次", () => {
  const onClose = vi.fn();
  render(<Toast kind="error" message="失败" onClose={onClose} />);
  settle();
  const button = screen.getByRole("button", { name: "关闭提示" });
  act(() => { button.click(); button.click(); });
  settle();
  expect(onClose).toHaveBeenCalledOnce();
});

it("重复提交相同的错误会重启计时，关闭后也可以重新触发", () => {
  function Form() {
    const [error, setError, token] = useFeedbackState<string | null>(null);
    return <><button onClick={() => setError("名称不能为空")}>保存</button>
      {error && <Toast kind="error" message={error} resetKey={token} onClose={() => setError(null)} />}</>;
  }
  render(<Form />);
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  advance(2000);
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  advance(1500);
  expect(screen.getByRole("alert")).toHaveTextContent("名称不能为空");
  advance(2000);
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  settle();
  expect(screen.getByRole("alert")).toHaveTextContent("名称不能为空");
});

it("提示显示期间状态反复变化时，始终是同一条提示，并重新计时", () => {
  const onClose = vi.fn();
  // 与查询库、浏览器等页面相同：resetKey 是整个页面状态，每次输入都会变化。
  function Page() {
    const [state, setState] = useState({ keyword: "", error: "加载失败" as string | null });
    return <>
      <input aria-label="关键字" value={state.keyword} onChange={(event) => setState((current) => ({ ...current, keyword: event.target.value }))} />
      {state.error && <Toast kind="error" message={state.error} resetKey={state} onClose={() => { onClose(); setState((current) => ({ ...current, error: null })); }} />}
    </>;
  }
  render(<Page />);
  settle();
  const shown = screen.getByRole("alert").closest("li");
  for (const keyword of ["a", "ab", "abc", "abcd", "abcde"]) {
    fireEvent.change(screen.getByLabelText("关键字"), { target: { value: keyword } });
    advance(1000);
    const items = document.querySelectorAll("[data-sonner-toast]");
    expect(items).toHaveLength(1);
    expect(items[0]).toBe(shown);
  }
  expect(onClose).not.toHaveBeenCalled();
  advance(2100);
  expect(onClose).toHaveBeenCalledOnce();
  settle();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("内容变化时在原提示上更新文案与类型", () => {
  const view = render(<Toast kind="error" message="保存失败" />);
  settle();
  const shown = screen.getByRole("alert").closest("li");
  view.rerender(<Toast kind="success" message="已保存" />);
  settle();
  expect(screen.getByRole("status").closest("li")).toBe(shown);
  expect(shown).toHaveTextContent("已保存");
  expect(shown).toHaveAttribute("data-type", "success");
  expect(screen.queryByText("保存失败")).not.toBeInTheDocument();
});

it("旧提示退场期间的新操作会弹出新提示，不会随旧提示消失", () => {
  const view = render(<Toast kind="error" message="操作失败" resetKey={1} />);
  settle();
  fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
  advance(100);
  view.rerender(<Toast kind="error" message="操作失败" resetKey={2} />);
  settle();
  settle();
  expect(screen.getByRole("alert")).toHaveTextContent("操作失败");
});
