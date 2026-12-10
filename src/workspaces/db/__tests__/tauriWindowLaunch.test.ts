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

  it("capabilities 允许数据库工作台所需的剪贴板写入与文件对话框权限", () => {
    const cap = JSON.parse(
      readFileSync(join(root, "src-tauri", "capabilities", "default.json"), "utf-8")
    ) as { permissions?: Array<string | { identifier?: string }> };
    const permissions = (cap.permissions ?? []).map((p) =>
      typeof p === "string" ? p : p.identifier ?? ""
    );
    expect(permissions).toEqual(
      expect.arrayContaining([
        "clipboard-manager:allow-write-text",
        "dialog:default",
        "core:window:allow-destroy",
      ])
    );
  });
});
