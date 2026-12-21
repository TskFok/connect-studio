import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { pickDirectory, pickOpenFile, pickSavePath } from "./localPaths";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("本机路径选择", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("保存、打开与目录选择都交给 Rust 对话框并透传取消结果", async () => {
    vi.mocked(invoke).mockResolvedValueOnce("/tmp/a.sql").mockResolvedValueOnce(null).mockResolvedValueOnce("/tmp");
    const filters = [{ name: "SQL", extensions: ["sql"] }];
    await expect(pickSavePath({ defaultName: "a.sql", filters })).resolves.toBe("/tmp/a.sql");
    await expect(pickOpenFile({ title: "选择", filters })).resolves.toBeNull();
    await expect(pickDirectory()).resolves.toBe("/tmp");
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["local_pick_save_path", { options: { defaultName: "a.sql", filters } }, undefined],
      ["local_pick_open_file", { options: { title: "选择", filters } }, undefined],
      ["local_pick_directory", { options: {} }, undefined],
    ]);
  });
});
