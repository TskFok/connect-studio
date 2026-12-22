import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Button } from "./button";
import { Input } from "./input";

describe("共享表单控件", () => {
  it("Button 默认不提交表单，显式 submit 才提交", () => {
    const onSubmit = vi.fn((event: React.FormEvent) => event.preventDefault());
    render(
      <form onSubmit={onSubmit}>
        <Button>普通</Button>
        <Button type="submit">提交</Button>
      </form>,
    );
    fireEvent.click(screen.getByRole("button", { name: "普通" }));
    expect(onSubmit).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "提交" }));
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it("asChild 不向子元素注入 type", () => {
    render(<Button asChild><a href="#docs">文档</a></Button>);
    expect(screen.getByRole("link", { name: "文档" })).not.toHaveAttribute("type");
  });

  it("紧凑档覆盖默认字号与图标尺寸，调用方类名优先", () => {
    render(<Button size="compact-sm" className="text-[10px]">紧凑</Button>);
    const button = screen.getByRole("button", { name: "紧凑" });
    expect(button).toHaveClass("[&_svg]:size-3.5", "[&_svg]:shrink-0", "text-[10px]");
    expect(button).not.toHaveClass("[&_svg]:size-4");
    expect(button).not.toHaveClass("text-xs");
  });

  it("Input 的 size 是样式变体，不会写成原生 size 属性", () => {
    render(<Input size="compact" aria-label="名称" autoComplete="new-password" />);
    const input = screen.getByLabelText("名称");
    expect(input).not.toHaveAttribute("size");
    expect(input).toHaveClass("text-xs");
    expect(input).toHaveAttribute("autocomplete", "new-password");
  });
});
