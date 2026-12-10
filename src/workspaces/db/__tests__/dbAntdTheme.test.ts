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
      const token = theme.getDesignToken(getDbAntdTheme(mode));

      expect(token).toMatchObject({
        colorPrimary: value("--accent"),
        colorPrimaryHover: value("--accent-hover"),
        colorSuccess: value("--ok"),
        colorWarning: value("--warn"),
        colorInfo: value("--info"),
        colorError: value("--danger"),
        colorErrorHover: value("--danger-hover"),
        colorBgElevated: value(mode === "dark" ? "--surface-2" : "--surface"),
        colorFillAlter: value("--surface-2"),
        colorBorder: value("--border"),
        colorBorderSecondary: value("--border"),
        colorTextTertiary: value("--text-3"),
        colorBgMask: value("--overlay"),
        borderRadius: 8,
        borderRadiusLG: 10,
        borderRadiusSM: 6,
        controlHeight: 34,
        controlHeightSM: 28,
        controlHeightLG: 38,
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
