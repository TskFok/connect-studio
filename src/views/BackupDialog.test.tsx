import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { renderShell } from "./testing/renderShell";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("默认合并、覆盖需要勾选，并可关闭后重置", async () => {
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  await renderShell();
  const dialog = document.querySelector<HTMLDialogElement>("#backupDialog")!;
  fireEvent.click(screen.getByRole("button", { name: "整体导入 / 导出" }));
  expect(dialog.open).toBe(true);
  expect(screen.getByRole("tab", { name: "导出全部" })).toHaveAttribute("aria-selected", "true");
  fireEvent.click(screen.getByRole("tab", { name: "导入全部" }));
  expect(screen.getByRole("radio", { name: /合并导入/ })).toBeChecked();
  expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: /覆盖替换/ }));
  expect(screen.getByRole("checkbox", { name: /我了解覆盖替换/ })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "导入备份文件" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "关闭整体备份" }));
  expect(dialog.open).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "整体导入 / 导出" }));
  fireEvent.click(screen.getByRole("tab", { name: "导入全部" }));
  expect(screen.getByRole("radio", { name: /合并导入/ })).toBeChecked();
});
