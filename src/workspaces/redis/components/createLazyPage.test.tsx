import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ErrorScopeContext } from "../../../components/workspace-error-boundary/ScopedErrorBoundary";
import { WorkspaceErrorBoundary } from "../../../components/workspace-error-boundary/WorkspaceErrorBoundary";
import { createLazyPage } from "./createLazyPage";

type PageProps = { name: string; active?: boolean };
const Page = ({ name }: PageProps) => <p>页面 {name}</p>;

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  vi.restoreAllMocks();
});

it("首次渲染才加载模块，并透传属性", async () => {
  const load = vi.fn().mockResolvedValue({ default: Page });
  const LazyPage = createLazyPage<PageProps>(load, "Browser");
  expect(load).not.toHaveBeenCalled();

  render(<LazyPage name="prod" />);
  expect(screen.getByRole("status")).toHaveTextContent("正在加载 Browser…");
  expect(await screen.findByText("页面 prod")).toBeInTheDocument();
  expect(load).toHaveBeenCalledTimes(1);
});

it("加载失败后可以重试", async () => {
  const load = vi.fn().mockRejectedValueOnce(new Error("缺少分包")).mockResolvedValue({ default: Page });
  const LazyPage = createLazyPage<PageProps>(load, "CLI");

  render(<LazyPage name="prod" />);
  expect(await screen.findByRole("alert")).toHaveTextContent("CLI 页面加载失败");
  fireEvent.click(screen.getByRole("button", { name: "重试" }));
  expect(await screen.findByText("页面 prod")).toBeInTheDocument();
  expect(load).toHaveBeenCalledTimes(2);
});

it("加载过的页面再次打开时直接渲染", async () => {
  const load = vi.fn().mockResolvedValue({ default: Page });
  const LazyPage = createLazyPage<PageProps>(load, "CLI");

  const view = render(<LazyPage name="prod" />);
  await screen.findByText("页面 prod");
  view.unmount();
  render(<LazyPage name="staging" />);
  expect(screen.getByText("页面 staging")).toBeInTheDocument();
  expect(load).toHaveBeenCalledTimes(1);
});

it("加载失败后离开再打开会重新加载", async () => {
  const load = vi.fn().mockRejectedValueOnce(new Error("缺少分包")).mockResolvedValue({ default: Page });
  const LazyPage = createLazyPage<PageProps>(load, "CLI");

  const view = render(<LazyPage name="prod" />);
  await screen.findByRole("alert");
  view.unmount();
  render(<LazyPage name="prod" />);
  expect(await screen.findByText("页面 prod")).toBeInTheDocument();
});

it("不可见时不显示加载与失败提示，切回后显示失败原因", async () => {
  let fail!: (error: Error) => void;
  const load = () => new Promise<{ default: typeof Page }>((_resolve, reject) => { fail = reject; });
  const LazyPage = createLazyPage<PageProps>(load, "Browser");

  const view = render(<LazyPage name="prod" active={false} />);
  expect(screen.queryByRole("status")).not.toBeInTheDocument();
  fail(new Error("缺少分包"));
  await vi.waitFor(() => expect(console.error).toHaveBeenCalled());
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();

  view.rerender(<LazyPage name="prod" active />);
  expect(await screen.findByRole("alert")).toHaveTextContent("Browser 页面加载失败");
});

it("页面渲染错误仍由工作台根级边界处理", async () => {
  const Broken = () => { throw new Error("渲染异常"); };
  const LazyPage = createLazyPage(() => Promise.resolve({ default: Broken }), "Browser");

  render(
    <ErrorScopeContext.Provider value="Redis">
      <WorkspaceErrorBoundary><LazyPage /></WorkspaceErrorBoundary>
    </ErrorScopeContext.Provider>,
  );
  expect(await screen.findByText("Redis工作台遇到了错误")).toBeInTheDocument();
  expect(screen.getByText("渲染异常")).toBeInTheDocument();
  expect(screen.queryByText(/页面加载失败/)).not.toBeInTheDocument();
});
