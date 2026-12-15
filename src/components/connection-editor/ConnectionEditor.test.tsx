import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  ConnectionEditorBanner,
  ConnectionEditorSection,
  ConnectionEditorSegmented,
  ConnectionEditorShell,
} from "./ConnectionEditor";

describe("ConnectionEditor shared primitives", () => {
  it("渲染统一页头、模式徽章、返回按钮、内容区与固定底栏", () => {
    const onBack = vi.fn();
    const onSubmit = vi.fn((event: React.FormEvent<HTMLFormElement>) => {
      event.preventDefault();
    });

    const { container } = render(
      <ConnectionEditorShell
        emblem="DB"
        emblemTone="db"
        mode="create"
        title="新建连接"
        titleId="test-editor-title"
        subtitle="填写数据库连接信息"
        onBack={onBack}
        onSubmit={onSubmit}
        feedback={
          <ConnectionEditorBanner
            tone="ok"
            message="连接测试成功"
          />
        }
        footerLeft={<button type="button">测试连接</button>}
        footerRight={<button type="submit">保存</button>}
      >
        <ConnectionEditorSection title="基本信息" description="地址与端口">
          <input aria-label="连接名称" defaultValue="Prod DB" />
        </ConnectionEditorSection>
      </ConnectionEditorShell>,
    );

    expect(screen.getByRole("heading", { level: 2, name: "新建连接" })).toBeInTheDocument();
    expect(screen.getByText("新建模式")).toBeInTheDocument();
    expect(screen.getByText("填写数据库连接信息")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("连接测试成功");

    fireEvent.click(screen.getByRole("button", { name: "返回连接列表" }));
    expect(onBack).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(onSubmit).toHaveBeenCalledTimes(1);

    expect(container.querySelector(".cs-conn-editor-body")).toContainElement(
      screen.getByLabelText("连接名称"),
    );
    expect(container.querySelector(".cs-conn-editor-foot")).toContainElement(
      screen.getByRole("button", { name: "保存" }),
    );
  });

  it("支持分段选择器切换、折叠分组和可关闭反馈横幅", () => {
    const onChange = vi.fn();
    const onClose = vi.fn();

    render(
      <div>
        <ConnectionEditorSegmented
          ariaLabel="认证方式"
          value="password"
          onChange={onChange}
          options={[
            { value: "password", label: "密码认证" },
            { value: "key", label: "密钥认证" },
          ]}
        />
        <ConnectionEditorSection title="高级设置" collapsible defaultOpen={false}>
          <p>高级内容</p>
        </ConnectionEditorSection>
        <ConnectionEditorBanner
          tone="danger"
          message="认证失败"
          onClose={onClose}
        />
      </div>,
    );

    expect(screen.getByRole("button", { name: "密码认证" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    fireEvent.click(screen.getByRole("button", { name: "密钥认证" }));
    expect(onChange).toHaveBeenCalledWith("key");

    expect(screen.queryByText("高级内容")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /高级设置/ }));
    expect(screen.getByText("高级内容")).toBeInTheDocument();

    expect(screen.getByRole("alert")).toHaveTextContent("认证失败");
    fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
