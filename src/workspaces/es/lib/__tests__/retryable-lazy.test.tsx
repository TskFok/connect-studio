import { fireEvent, render, screen } from "@testing-library/react";
import { Suspense } from "react";
import { expect, it, vi } from "vitest";
import { PageLoadBoundary } from "../../components/page-load-boundary";
import { createRetryableLazy } from "../retryable-lazy";

it("重试重新调用模块加载函数，并复用成功的模块", async () => {
  const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
  const load = vi.fn()
    .mockRejectedValueOnce(new Error("Unable to preload CSS for tauri://localhost/assets/editor.css"))
    .mockResolvedValue({ default: () => <p>模块已加载</p> });
  const LazyPage = createRetryableLazy(load);

  function Workspace() {
    return (
      <PageLoadBoundary pathname="/console">
        <Suspense fallback={<p>加载中</p>}>
          <LazyPage />
        </Suspense>
      </PageLoadBoundary>
    );
  }

  try {
    const view = render(<Workspace />);
    expect(await screen.findByRole("alert")).toHaveTextContent("页面加载失败");
    expect(load).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "重试加载" }));
    expect(await screen.findByText("模块已加载")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);

    view.unmount();
    render(<Workspace />);
    expect(screen.getByText("模块已加载")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  } finally {
    consoleError.mockRestore();
  }
});
