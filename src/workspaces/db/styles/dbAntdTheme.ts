import { theme as antdTheme, type ThemeConfig } from "antd";
import type { ThemeMode } from "../stores/themeStore";

const tableLayout = {
  headerBorderRadius: 0,
  cellPaddingBlockSM: 8,
  cellPaddingInlineSM: 12,
};

export function getDbAntdTheme(mode: ThemeMode): ThemeConfig {
  const isDark = mode === "dark";
  const algorithm = isDark ? antdTheme.darkAlgorithm : antdTheme.defaultAlgorithm;
  const css = typeof document === "undefined"
    ? undefined
    : getComputedStyle(document.documentElement);
  const read = (name: string) => css?.getPropertyValue(name).trim() ?? "";
  const accent = read("--accent");
  const controlHeightSM = Number.parseFloat(read("--cs-control-sm"));

  // 单独挂载组件时，宿主样式表可能还未载入。
  if (!accent) {
    return {
      algorithm,
      components: { Table: tableLayout, Tree: { titleHeight: 28 } },
    };
  }

  const accentHover = read("--accent-hover");
  const accentSoft = read("--accent-soft");
  const accentBorder = read("--accent-border");
  const surface = read("--surface");
  const surface2 = read("--surface-2");
  const surface3 = read("--surface-3");
  const border = read("--border");
  const text1 = read("--text-1");
  const text2 = read("--text-2");
  const text3 = read("--text-3");
  const solidFg = read("--solid-fg");
  const dangerHover = read("--danger-hover");
  const palette = {
    colorPrimary: accent,
    colorSuccess: read("--ok"),
    colorWarning: read("--warn"),
    colorInfo: read("--info"),
    colorError: read("--danger"),
  };

  return {
    // AntD 深色算法会重新计算基础色。组件的派生色仍由算法生成。
    algorithm: (seed) => ({ ...algorithm(seed), ...palette }),
    token: {
      ...palette,
      colorPrimaryHover: accentHover,
      colorPrimaryActive: accentHover,
      colorPrimaryBg: accentSoft,
      colorPrimaryBgHover: accentSoft,
      colorPrimaryBorder: accentBorder,
      colorPrimaryText: accent,
      colorPrimaryTextHover: accentHover,
      colorPrimaryTextActive: accentHover,
      colorSuccessBg: read("--ok-soft"),
      colorSuccessBorder: read("--ok-border"),
      colorSuccessText: palette.colorSuccess,
      colorWarningBg: read("--warn-soft"),
      colorWarningBorder: read("--warn-border"),
      colorWarningText: palette.colorWarning,
      colorInfoBg: read("--info-soft"),
      colorInfoBorder: read("--info-border"),
      colorInfoText: palette.colorInfo,
      colorErrorBg: read("--danger-soft"),
      colorErrorBorder: read("--danger-border"),
      colorErrorText: palette.colorError,
      colorErrorHover: dangerHover,
      colorErrorActive: dangerHover,
      colorBgLayout: read("--bg-app"),
      colorBgContainer: surface,
      colorBgElevated: isDark ? surface2 : surface,
      colorBgMask: read("--overlay"),
      colorFillAlter: surface2,
      colorFillQuaternary: surface2,
      colorFillTertiary: surface3,
      colorBorder: border,
      colorBorderSecondary: border,
      colorText: text1,
      colorTextSecondary: text2,
      colorTextTertiary: text3,
      colorTextPlaceholder: text3,
      colorTextLightSolid: read("--text-inv"),
      controlItemBgHover: surface3,
      controlItemBgActive: accentSoft,
      controlItemBgActiveHover: "color-mix(in srgb, var(--accent-soft) 70%, var(--accent-border))",
      controlOutline: "color-mix(in srgb, var(--accent) calc(var(--focus-ring-opacity) * 100%), transparent)",
      controlOutlineWidth: 3,
      boxShadow: read("--shadow-md"),
      boxShadowSecondary: read("--shadow-lg"),
      boxShadowTertiary: read("--shadow-sm"),
      borderRadius: Number.parseFloat(read("--cs-radius-md")),
      borderRadiusLG: Number.parseFloat(read("--cs-radius-lg")),
      borderRadiusSM: Number.parseFloat(read("--cs-radius-sm")),
      controlHeight: Number.parseFloat(read("--cs-control-md")),
      controlHeightSM,
      controlHeightLG: Number.parseFloat(read("--cs-control-lg")),
      fontSize: Number.parseFloat(read("--cs-font-size-base")),
      fontSizeSM: Number.parseFloat(read("--cs-font-size-sm")),
      fontSizeLG: Number.parseFloat(read("--cs-font-size-lg")),
      fontFamily: read("--sans"),
      fontFamilyCode: read("--mono"),
    },
    components: {
      Button: {
        primaryColor: solidFg,
        dangerColor: solidFg,
      },
      Table: {
        ...tableLayout,
        headerBg: surface2,
        headerColor: text3,
        borderColor: border,
        rowHoverBg: surface2,
      },
      Tabs: {
        cardBg: surface2,
        itemColor: text2,
        itemSelectedColor: text1,
        itemHoverColor: text1,
        inkBarColor: accent,
      },
      Tree: {
        nodeHoverBg: surface3,
        nodeSelectedBg: accentSoft,
        directoryNodeSelectedBg: accentSoft,
        directoryNodeSelectedColor: text1,
        titleHeight: controlHeightSM,
      },
      Modal: {
        contentBg: surface,
        headerBg: surface,
      },
      Drawer: {
        colorBgElevated: surface2,
      },
    },
  };
}
