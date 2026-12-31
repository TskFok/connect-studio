import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

describe("Tauri 窗口启动与剪贴板权限配置", () => {
  const root = process.cwd();

  it("主窗口默认不强制最大化，窗口状态交由 Connect Studio 宿主的 window-state 插件管理", () => {
    const conf = JSON.parse(
      readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf-8")
    ) as {
      app?: {
        windows?: Array<{ maximized?: boolean; visible?: boolean }>;
      };
    };
    const windows = conf.app?.windows ?? [];
    expect(windows.length).toBeGreaterThan(0);
    expect(windows[0]?.maximized).not.toBe(true);
    const libRs = readFileSync(join(root, "src-tauri", "src", "lib.rs"), "utf-8");
    expect(libRs).toContain("tauri_plugin_window_state");
  });

  const readPermissions = () => {
    const cap = JSON.parse(
      readFileSync(join(root, "src-tauri", "capabilities", "default.json"), "utf-8")
    ) as { permissions?: Array<string | { identifier?: string }> };
    return (cap.permissions ?? []).map((p) =>
      typeof p === "string" ? p : p.identifier ?? ""
    );
  };

  it("capabilities 允许数据库工作台所需的文件对话框权限", () => {
    expect(readPermissions()).toContain("dialog:default");
  });

  it("capabilities 不开放剪贴板插件自带的命令，避免在非主线程写入导致崩溃", () => {
    // 写入须走 write_clipboard_text 命令，由 Rust 端切换到主线程执行。
    expect(
      readPermissions().filter((p) => p.startsWith("clipboard-manager:"))
    ).toEqual([]);
  });

  it("capabilities 不允许前端直接销毁窗口，避免绕过数据任务未结束的确认", () => {
    // 关闭窗口须走 finish_window_close 命令，由 Rust 端重新判定后再销毁。
    expect(readPermissions()).not.toContain("core:window:allow-destroy");
  });
});
