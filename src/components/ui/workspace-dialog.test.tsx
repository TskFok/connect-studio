import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { WorkspaceDialog, type WorkspaceDialogProps } from "./workspace-dialog";

function renderDialog(props: Partial<WorkspaceDialogProps> = {}) {
  const onClose = vi.fn();
  const onConfirm = vi.fn();
  const view = render(
    <WorkspaceDialog
      open
      title="编辑请求"
      description="修改名称"
      onClose={onClose}
      onConfirm={onConfirm}
      footer={<button type="button">保存</button>}
      {...props}
    >
      <input aria-label="名称" />
      <textarea aria-label="备注" />
    </WorkspaceDialog>,
  );
  return { onClose, onConfirm, ...view };
}

describe("WorkspaceDialog", () => {
  it("渲染在调用处并带有可访问名称与描述", () => {
    const { container } = renderDialog();
    const dialog = screen.getByRole("dialog", { name: "编辑请求" });
    expect(container).toContainElement(dialog);
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveAccessibleDescription("修改名称");
  });

  it("不锁定宿主：body 仍可点击，焦点可移到弹窗外且不会关闭弹窗", () => {
    const outside = document.createElement("input");
    document.body.append(outside);
    const { onClose } = renderDialog();
    expect(document.body.style.pointerEvents).not.toBe("none");
    outside.focus();
    expect(outside).toHaveFocus();
    expect(onClose).not.toHaveBeenCalled();
    outside.remove();
  });

  it("Enter 仅在弹窗内的单行输入或面板上触发确认", () => {
    const { onConfirm } = renderDialog();
    expect(screen.getByRole("dialog")).toHaveFocus();
    fireEvent.keyDown(document.body, { key: "Enter" });
    fireEvent.keyDown(screen.getByLabelText("备注"), { key: "Enter" });
    fireEvent.keyDown(screen.getByRole("button", { name: "保存" }), { key: "Enter" });
    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter", isComposing: true });
    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter", metaKey: true });
    expect(onConfirm).not.toHaveBeenCalled();

    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter" });
    expect(onConfirm).toHaveBeenCalledTimes(2);
  });

  it("confirmDisabled 时 Enter 不触发确认", () => {
    const { onConfirm } = renderDialog({ confirmDisabled: true });
    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter" });
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it("Escape、遮罩与关闭按钮都会关闭，点击面板内部不会", () => {
    const { onClose } = renderDialog();
    const dialog = screen.getByRole("dialog");
    fireEvent.click(dialog);
    fireEvent.keyDown(dialog, { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(dialog, { key: "Escape" });
    fireEvent.click(dialog.parentElement!);
    fireEvent.click(screen.getByRole("button", { name: "关闭弹窗" }));
    expect(onClose).toHaveBeenCalledTimes(3);
  });

  it("dismissible=false 时忽略 Escape 与遮罩点击", () => {
    const { onClose } = renderDialog({ dismissible: false });
    const dialog = screen.getByRole("dialog");
    fireEvent.keyDown(dialog, { key: "Escape" });
    fireEvent.click(dialog.parentElement!);
    expect(screen.queryByRole("button", { name: "关闭弹窗" })).not.toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it.each([false, true])("关闭后焦点回到触发元素（内容自动聚焦=%s）", async (autoFocus) => {
    function Host() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>打开</button>
          <WorkspaceDialog open={open} title="导出" onClose={() => setOpen(false)}>
            <input aria-label="密码" autoFocus={autoFocus} />
          </WorkspaceDialog>
        </>
      );
    }
    render(<Host />);
    const trigger = screen.getByRole("button", { name: "打开" });
    trigger.focus();
    fireEvent.click(trigger);
    expect(autoFocus ? screen.getByLabelText("密码") : screen.getByRole("dialog")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() => expect(trigger).toHaveFocus());
  });
});
