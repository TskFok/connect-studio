import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { WorkspaceDialog, type WorkspaceDialogProps } from "./workspace-dialog";
import { WorkspaceVisibleContext } from "./workspace-visible";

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
    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter", shiftKey: true });
    expect(onConfirm).not.toHaveBeenCalled();

    fireEvent.keyDown(screen.getByLabelText("名称"), { key: "Enter" });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter" });
    expect(onConfirm).toHaveBeenCalledTimes(2);
  });

  it("长按 Enter 产生的重复按键不触发确认", () => {
    const { onConfirm } = renderDialog();
    const panel = screen.getByRole("dialog");
    expect(fireEvent.keyDown(panel, { key: "Enter", repeat: true })).toBe(false);
    expect(onConfirm).not.toHaveBeenCalled();
    fireEvent.keyDown(panel, { key: "Enter" });
    expect(onConfirm).toHaveBeenCalledTimes(1);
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

  it("Tab 在弹窗内循环", () => {
    renderDialog({ footer: <button type="button">最后</button> });
    const [first, last] = [screen.getByRole("button", { name: "关闭弹窗" }), screen.getByRole("button", { name: "最后" })];
    last.focus();
    fireEvent.keyDown(last, { key: "Tab" });
    expect(first).toHaveFocus();
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(last).toHaveFocus();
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

describe("所在工作台隐藏时", () => {
  /** 两个工作台各有一个弹窗，后打开的“乙”在弹层顺序的最上面。 */
  function Workspaces({ visible, onClose }: { visible: "甲" | "乙"; onClose: (title: string) => void }) {
    return ["甲", "乙"].map((title) => (
      <WorkspaceVisibleContext.Provider key={title} value={visible === title}>
        <div hidden={visible !== title}>
          <WorkspaceDialog open title={title} onClose={() => onClose(title)}>
            <input aria-label={`${title}草稿`} />
          </WorkspaceDialog>
        </div>
      </WorkspaceVisibleContext.Provider>
    ));
  }
  const dialog = (name: string) => screen.getByRole("dialog", { name, hidden: true });

  it("Escape 只关闭当前工作台的弹窗，切换后随之改变，草稿保留", () => {
    const onClose = vi.fn();
    const { rerender } = render(<Workspaces visible="乙" onClose={onClose} />);
    const [first, second] = [dialog("甲"), dialog("乙")];
    fireEvent.change(screen.getByLabelText("乙草稿"), { target: { value: "未保存" } });

    rerender(<Workspaces visible="甲" onClose={onClose} />);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose.mock.calls).toEqual([["甲"]]);

    rerender(<Workspaces visible="乙" onClose={onClose} />);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose.mock.calls).toEqual([["甲"], ["乙"]]);
    expect([dialog("甲"), dialog("乙")]).toEqual([first, second]);
    expect(screen.getByLabelText("乙草稿")).toHaveValue("未保存");
  });

  it.each([false, true])("不占用 Escape，也不在隐藏或重新显示时移动焦点（内容自动聚焦=%s）", async (autoFocus) => {
    const onClose = vi.fn();
    const view = (visible: boolean) => (
      <>
        <button type="button">其他工作台</button>
        <WorkspaceVisibleContext.Provider value={visible}>
          <WorkspaceDialog open title="导出" onClose={onClose}>
            <input aria-label="名称" autoFocus={autoFocus} />
          </WorkspaceDialog>
        </WorkspaceVisibleContext.Provider>
      </>
    );
    const { rerender } = render(view(true));
    const other = screen.getByRole("button", { name: "其他工作台" });
    rerender(view(false));
    act(() => other.focus());
    // 返回 true 表示没有被 preventDefault，其他工作台仍可处理。
    expect(fireEvent.keyDown(other, { key: "Escape" })).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => { await new Promise((resolve) => setTimeout(resolve)); });
    expect(other).toHaveFocus();

    rerender(view(true));
    expect(other).toHaveFocus();
  });
});
