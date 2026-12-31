import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { writeText } from "../../../services/clipboard";
import { PageLoadBoundary } from "../components/page-load-boundary";

vi.mock("../../../services/clipboard", () => ({ writeText: vi.fn() }));

function Broken(): never {
  throw new Error("渲染失败");
}

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal("isTauri", true);
  vi.mocked(writeText).mockReset();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function copySummary() {
  render(<PageLoadBoundary pathname="/console"><Broken /></PageLoadBoundary>);
  fireEvent.click(screen.getByRole("button", { name: "复制错误摘要" }));
}

it("桌面应用中通过共用的剪贴板服务复制错误摘要", async () => {
  vi.mocked(writeText).mockResolvedValue(undefined);
  copySummary();
  expect(await screen.findByText("已复制")).toBeInTheDocument();
  expect(writeText).toHaveBeenCalledWith(expect.stringContaining("/console"));
});

it("桌面应用中复制失败时提示手动选择", async () => {
  vi.mocked(writeText).mockRejectedValue("写入剪贴板失败：不可用");
  copySummary();
  expect(await screen.findByText("复制失败，可手动选择摘要。")).toBeInTheDocument();
});
