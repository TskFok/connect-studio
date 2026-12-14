import { fireEvent, waitFor } from "@testing-library/dom";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

const mocks = vi.hoisted(() => ({
  closeApi: vi.fn(), resumeApi: vi.fn(), resumeEs: vi.fn(), flushEs: vi.fn(),
}));
vi.mock("./services/backend", () => ({ getAppInfo: vi.fn() }));
vi.mock("./views/data", () => ({ initCommandPalette: () => ({ close: vi.fn() }) }));
vi.mock("./views/terminal", () => ({ initTerminalWorkspace: () => ({ closeHostModal: vi.fn() }) }));
vi.mock("./views/db", () => ({ initDbWorkspace: () => ({}) }));
vi.mock("./views/redis", () => ({ initRedisWorkspace: () => ({}) }));
vi.mock("./views/es", () => ({ initEsWorkspace: () => ({ flushBackupState: mocks.flushEs }) }));
vi.mock("./views/api", () => ({
  initApiWorkspace: () => ({ closeModals: mocks.closeApi, flushBackupState: async () => mocks.resumeApi }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: async () => "backup.json" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockResolvedValue({}) }));

it("宿主优先处理备份 Escape，备份结束或 ES 保存失败都释放 API 写队列", async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: vi.fn(), setItem: vi.fn() });
  const underlying = vi.fn();
  document.addEventListener("keydown", underlying);
  try {
    await import("./main");
    const dialog = document.querySelector<HTMLDialogElement>("#backupDialog")!;
    dialog.showModal = () => { dialog.open = true; };
    dialog.close = () => { dialog.open = false; };
    fireEvent.click(document.querySelector("#backupBtn")!);
    fireEvent.keyDown(dialog, { key: "Escape", isComposing: true });
    expect(dialog.open).toBe(true);
    expect(fireEvent.keyDown(dialog, { key: "Escape" })).toBe(false);
    expect(dialog.open).toBe(false);
    expect(underlying).not.toHaveBeenCalled();
    expect(mocks.closeApi).not.toHaveBeenCalled();

    fireEvent.click(document.querySelector("#backupBtn")!);
    const submit = () => {
      for (const id of ["backupExportPassword", "backupExportConfirm"]) {
        fireEvent.input(document.getElementById(id)!, { target: { value: "abc" } });
      }
      fireEvent.submit(document.querySelector("#backupExportForm")!);
    };
    mocks.flushEs.mockRejectedValueOnce(new Error("保存失败")).mockResolvedValueOnce(mocks.resumeEs);
    submit();
    await waitFor(() => expect(mocks.resumeApi).toHaveBeenCalledOnce());
    expect(invoke).not.toHaveBeenCalled();
    submit();
    await waitFor(() => expect(mocks.resumeApi).toHaveBeenCalledTimes(2));
    expect(invoke).toHaveBeenCalledOnce();
    expect(mocks.resumeEs).toHaveBeenCalledOnce();
  } finally {
    document.removeEventListener("keydown", underlying);
    document.body.replaceChildren();
    vi.unstubAllGlobals();
  }
});
