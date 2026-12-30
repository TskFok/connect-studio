import { describe, expect, it, vi } from "vitest";
import type { BackupCounts } from "../ipc/bindings";
import { backupInputError, createBackupCoordinator } from "./backup";

describe("整体备份", () => {
  it("校验导出密码和覆盖确认", () => {
    expect(backupInputError("export", " ", "", "", "merge", false)).toContain("密码");
    expect(backupInputError("export", "abc", "abd", "", "merge", false)).toContain("一致");
    expect(backupInputError("import", "abc", "", "", "merge", false)).toContain("文件");
    expect(backupInputError("import", "abc", "", "backup.json", "replace", false)).toContain("确认");
    expect(backupInputError("import", "abc", "", "backup.json", "merge", false)).toBeNull();
    expect(backupInputError("import", "abc", "", "backup.json", "replace", true)).toBeNull();
  });

  it("导出先落盘，导入先校验，并在提交后先刷新终端", async () => {
    const calls: string[] = [];
    const counts = {} as BackupCounts;
    const ipc = {
      exportGlobalBackup: vi.fn(async () => { calls.push("export_global_backup"); return counts; }),
      prepareGlobalBackup: vi.fn(async () => { calls.push("prepare_global_backup"); return "token"; }),
      applyGlobalBackup: vi.fn(async () => { calls.push("apply_global_backup"); return counts; }),
      discardGlobalBackup: vi.fn(async () => { calls.push("discard_global_backup"); }),
    };
    const backup = createBackupCoordinator({
      ipc,
      flush: async () => { calls.push("flush"); },
      reloadTerminal: async () => { calls.push("terminal"); },
      reloadWorkspaces: async () => { calls.push("workspaces"); },
    });
    await backup.export("backup.json", "abc");
    await backup.import("backup.json", "abc", "merge");
    expect(calls).toEqual([
      "flush", "export_global_backup", "prepare_global_backup", "flush",
      "apply_global_backup", "terminal", "workspaces",
    ]);
    expect(ipc.applyGlobalBackup).toHaveBeenCalledWith("token", "merge");
  });

  it("备份校验失败时不保存草稿或刷新", async () => {
    const flush = vi.fn();
    const reload = vi.fn();
    const backup = createBackupCoordinator({
      ipc: {
        exportGlobalBackup: vi.fn(),
        prepareGlobalBackup: vi.fn().mockRejectedValue("备份密码错误或文件已损坏"),
        applyGlobalBackup: vi.fn(),
        discardGlobalBackup: vi.fn(),
      },
      flush, reloadTerminal: reload, reloadWorkspaces: reload,
    });
    await expect(backup.import("backup.json", "abc", "replace")).rejects.toContain("密码错误");
    expect(flush).not.toHaveBeenCalled();
    expect(reload).not.toHaveBeenCalled();
  });
});
