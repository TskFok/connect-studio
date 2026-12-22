// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FilePathInput } from "../components/common/FilePathInput";
import { ConnectionForm } from "../components/connection/ConnectionForm";
import { useConnectionStore } from "../stores/connectionStore";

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
  });

  function renderForm() {
    return render(
      <div className="db-workspace-root">
        <div className="connection-form-page">
          <ConnectionForm />
        </div>
      </div>,
    );
  }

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

  it("文件路径输入框和选择按钮同步禁用", () => {
    render(
      <FilePathInput
        disabled
        value=""
        onChange={vi.fn()}
        placeholder="证书路径"
        dialogTitle="选择证书"
      />,
    );

    expect(screen.getByPlaceholderText("证书路径")).toBeDisabled();
    expect(screen.getByRole("button", { name: "选择证书" })).toBeDisabled();
  });
});
