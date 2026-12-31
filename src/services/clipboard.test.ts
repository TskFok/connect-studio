import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { writeText } from "./clipboard";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("写入剪贴板", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("通过在主线程写入的应用命令复制，不调用插件自带的命令", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(writeText("SELECT 1")).resolves.toBeUndefined();
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["write_clipboard_text", { text: "SELECT 1" }, undefined],
    ]);
  });

  it("写入失败时抛出后端错误", async () => {
    vi.mocked(invoke).mockRejectedValueOnce("写入剪贴板失败：不可用");
    await expect(writeText("SELECT 1")).rejects.toBe("写入剪贴板失败：不可用");
  });
});
