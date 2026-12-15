import { theme } from "antd";
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { getDbAntdTheme } from "../styles/dbAntdTheme";

it("按宿主主题解析 AntD 的语义色和控件尺寸", () => {
  const host = document.documentElement;
  const previousTheme = host.getAttribute("data-theme");
  const style = document.createElement("style");
  style.textContent = readFileSync("src/styles/tokens.css", "utf8");
  document.head.append(style);

  try {
    for (const mode of ["light", "dark"] as const) {
      host.dataset.theme = mode;
      const css = getComputedStyle(host);
      const value = (name: string) => css.getPropertyValue(name).trim();
      const config = getDbAntdTheme(mode);
      const token = theme.getDesignToken(config);

      expect(token).toMatchObject({
        colorPrimary: value("--accent"),
        colorPrimaryHover: value("--accent-hover"),
        colorSuccess: value("--ok"),
        colorWarning: value("--warn"),
        colorInfo: value("--info"),
        colorError: value("--danger"),
        colorErrorHover: value("--danger-hover"),
        colorErrorBorderHover: value("--danger-hover"),
        colorBgContainer: value("--surface"),
        colorBgElevated: value("--surface"),
        colorFillAlter: value("--surface-2"),
        colorBorder: value("--border-strong"),
        colorBorderSecondary: value("--border"),
        colorTextTertiary: value("--text-3"),
        colorTextPlaceholder: value("--text-3"),
        colorBgContainerDisabled: value("--surface-3"),
        controlOutline: value("--focus-ring-color"),
        controlOutlineWidth: 3,
        colorBgMask: value("--overlay"),
        fontSize: 13,
        borderRadius: 8,
        borderRadiusLG: 10,
        borderRadiusSM: 6,
        controlHeight: 34,
        controlHeightSM: 28,
        controlHeightLG: 38,
      });
      expect(config.components?.Button).toMatchObject({
        colorPrimary: value("--accent-solid"),
        primaryColor: value("--solid-fg"),
        dangerColor: value("--solid-fg"),
      });
      expect(config.components?.Table).toMatchObject({
        headerBg: value("--surface-2"),
        headerColor: value("--text-2"),
        borderColor: value("--border"),
      });
    }
  } finally {
    style.remove();
    if (previousTheme === null) {
      host.removeAttribute("data-theme");
    } else {
      host.setAttribute("data-theme", previousTheme);
    }
  }
});
