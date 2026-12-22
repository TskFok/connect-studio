import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ShortcutsHelpModal } from "../components/common/ShortcutsHelpModal";

describe("ShortcutsHelpModal", () => {
  it("列出快捷键并可用 Escape 关闭", () => {
    const onClose = vi.fn();
    render(<ShortcutsHelpModal open onClose={onClose} />);
    const dialog = screen.getByRole("dialog", { name: "键盘快捷键" });
    expect(dialog).toHaveTextContent("新建连接");
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("关闭时不渲染", () => {
    render(<ShortcutsHelpModal open={false} onClose={vi.fn()} />);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
