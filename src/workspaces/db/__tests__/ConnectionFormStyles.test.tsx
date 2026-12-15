// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { ConfigProvider } from "antd";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FilePathInput } from "../components/common/FilePathInput";
import { ConnectionForm } from "../components/connection/ConnectionForm";
import { useConnectionStore } from "../stores/connectionStore";
import { getDbAntdTheme } from "../styles/dbAntdTheme";

const hostStyles = readFileSync("src/styles/main.css", "utf8")
  .replace('@import "./tokens.css";', readFileSync("src/styles/tokens.css", "utf8"))
  .replace(
    '@import "./connection-hub.css";',
    readFileSync("src/styles/connection-hub.css", "utf8"),
  )
  .replace(
    '@import "./connection-editor.css";',
    readFileSync("src/styles/connection-editor.css", "utf8"),
  );
const dbStyles = readFileSync("src/workspaces/db/styles/db-workspace.css", "utf8");

describe("数据库连接表单样式", () => {
  const style = document.createElement("style");

  beforeEach(() => {
    style.textContent = hostStyles + dbStyles;
    document.head.append(style);
    useConnectionStore.setState({ editingConnection: null, loading: false });
  });

  afterEach(() => {
    style.remove();
    document.documentElement.removeAttribute("data-theme");
  });

  function renderForm(mode: "light" | "dark" = "light") {
    document.documentElement.dataset.theme = mode;
    return render(
      <ConfigProvider theme={getDbAntdTheme(mode)}>
        <div className="db-workspace-root">
          <div className="connection-form-page">
            <ConnectionForm />
          </div>
        </div>
      </ConfigProvider>,
    );
  }

  it.each(["light", "dark"] as const)("在 %s 主题下保留 AntD 控件的间距", (mode) => {
    const stylesBeforeRender = new Set(document.head.querySelectorAll("style"));
    // DB 测试的公共 setup 默认只保留隐藏规则，这里启用真实的 AntD 样式注入。
    const injectStyles = vi
      .spyOn(HTMLStyleElement.prototype, "innerHTML", "set")
      .mockImplementation(function (this: HTMLStyleElement, css: string) {
        this.textContent = css;
      });
    try {
      const { container } = renderForm(mode);
      fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
      fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
      fireEvent.click(container.querySelector(".ant-collapse-header")!);

      const css = (selector: string) =>
        getComputedStyle(container.querySelector(selector)!);

      expect(css("#name").paddingLeft).toBe("11px");
      expect(css(".ant-input-affix-wrapper:has(#password)").paddingLeft).toBe(
        "11px",
      );
      expect(css("#port").paddingLeft).toBe("11px");
      expect(css(".ant-select-selector").paddingLeft).toBe("11px");
      expect(css(".ant-select").height).toBe("34px");
      expect(css("#sessionInitLines").paddingLeft).toBe("11px");
      expect(css("#sslCaPath").paddingLeft).toBe("11px");
      expect(css("#sshKeyPath").paddingLeft).toBe("11px");
      expect(css(".ant-space-compact .ant-btn").paddingLeft).toBe("15px");
      expect(css(".ant-space-compact .ant-btn").height).toBe("34px");
    } finally {
      injectStyles.mockRestore();
      for (const node of document.head.querySelectorAll("style")) {
        if (!stylesBeforeRender.has(node)) node.remove();
      }
    }
  });

  it("工作台的原生元素重置不会覆盖前置组件样式", () => {
    style.textContent = dbStyles;
    const componentStyles = document.createElement("style");
    componentStyles.textContent =
      ":where(.css-form).ant-form-item { margin-bottom: 24px; }";
    document.head.prepend(componentStyles);

    try {
      const { container } = render(
        <div className="db-workspace-root">
          <h2>数据库工作台</h2>
          <div className="density-seg"><button>行高</button></div>
          <div className="css-form ant-form-item" />
        </div>,
      );
      expect(getComputedStyle(container.querySelector("h2")!).marginTop).toBe("0px");
      expect(getComputedStyle(container.querySelector(".density-seg")!).padding).toBe("2px");
      expect(
        getComputedStyle(container.querySelector(".ant-form-item")!).marginBottom,
      ).toBe("24px");
    } finally {
      componentStyles.remove();
    }
  });

  it("为滚动区内的焦点阴影留白，并将底栏与字段对齐", () => {
    const { container } = renderForm();
    const editor = getComputedStyle(
      container.querySelector(".cs-conn-editor")!,
    );
    const scroll = getComputedStyle(
      container.querySelector(".connection-form-scroll")!,
    );
    const actionsInner = getComputedStyle(
      container.querySelector(".connection-form-actions .cs-conn-editor-foot-inner")!,
    );

    expect(editor.display).toBe("flex");
    expect(scroll.overflowY).toBe("auto");
    expect(parseFloat(scroll.paddingLeft)).toBeGreaterThan(3);
    expect(parseFloat(scroll.paddingTop)).toBeGreaterThan(3);
    expect(parseFloat(scroll.scrollPaddingBlock)).toBeGreaterThan(3);
    expect(scroll.paddingLeft).toBe(actionsInner.paddingLeft);
    expect(actionsInner.maxWidth).toBe("760px");
  });

  it("文件路径输入框和选择按钮同步应用禁用状态与尺寸", () => {
    render(
      <FilePathInput
        disabled
        size="small"
        placeholder="证书路径"
        dialogTitle="选择证书"
        buttonLabel="选择证书"
      />,
    );

    const input = screen.getByPlaceholderText("证书路径");
    const button = screen.getByRole("button", { name: "选择证书" });
    expect(input).toBeDisabled();
    expect(button).toBeDisabled();
    expect(input).toHaveClass("ant-input-sm");
    expect(button).toHaveClass("ant-btn-sm");
  });
});
