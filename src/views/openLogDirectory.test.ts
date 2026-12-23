import { fireEvent, screen, waitFor } from "@testing-library/dom";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createOpenLogDirectory } from "./openLogDirectory";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  document.body.replaceChildren(createOpenLogDirectory());
});

afterEach(() => document.body.replaceChildren());

it("请求后端打开目录，不传入任何路径", () => {
  vi.mocked(invoke).mockResolvedValue(null);
  fireEvent.click(screen.getByRole("button", { name: "打开日志目录" }));
  expect(invoke).toHaveBeenCalledOnce();
  const [command, args] = vi.mocked(invoke).mock.calls[0];
  expect(command).toBe("open_log_directory");
  expect(args).toBeUndefined();
});

it("失败时显示原因，再次点击后清除", async () => {
  vi.mocked(invoke).mockRejectedValueOnce("无法创建日志目录").mockResolvedValue(null);
  const button = screen.getByRole("button", { name: "打开日志目录" });
  fireEvent.click(button);
  await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("无法创建日志目录"));
  fireEvent.click(button);
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
});
