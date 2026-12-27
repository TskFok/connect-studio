import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DbWorkspace } from "../DbWorkspace";

vi.mock("../services/tauriCommands");
vi.mock("../components/connection/DbConnectionHub", () => ({
  DbConnectionHub: () => {
    throw new Error("模拟渲染崩溃");
  },
}));
vi.mock("../utils/crashBreadcrumbs", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../utils/crashBreadcrumbs")>()),
  copyTextWithBreadcrumb: vi.fn().mockResolvedValue(undefined),
}));

it("工作台崩溃后，错误页的操作提示仍能显示", async () => {
  const spy = vi.spyOn(console, "error").mockImplementation(() => {});
  render(<DbWorkspace active theme="light" />);

  fireEvent.click(
    await screen.findByRole("button", { name: "复制崩溃详情" })
  );

  // 提示插入页面时是透明的，下一次渲染后才可见。
  await waitFor(() =>
    expect(screen.getByText("崩溃详情已复制到剪贴板")).toBeVisible()
  );
  spy.mockRestore();
});
