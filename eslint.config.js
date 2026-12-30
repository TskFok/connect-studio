import globals from "globals";
import reactHooks from "eslint-plugin-react-hooks";
import tseslint from "typescript-eslint";
import layerBoundaries from "./scripts/eslint/layer-boundaries.mjs";
import noHandwrittenIpcTypes from "./scripts/eslint/no-handwritten-ipc-types.mjs";

const ANTD_RESTRICTIONS = [
  {
    group: ["antd", "antd/*", "@ant-design/*"],
    message: "antd 已移除：组件使用 src/components/ui（Radix + Tailwind），图标使用 lucide-react。",
  },
];

export default tseslint.config(
  {
    ignores: ["dist", "node_modules", "src-tauri", "coverage", "src/ipc/bindings.ts"],
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    languageOptions: {
      ecmaVersion: 2022,
      globals: globals.browser,
      parser: tseslint.parser,
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    linterOptions: {
      reportUnusedDisableDirectives: "error",
    },
    plugins: {
      "@typescript-eslint": tseslint.plugin,
      "react-hooks": reactHooks,
      studio: {
        rules: {
          "layer-boundaries": layerBoundaries,
          "no-handwritten-ipc-types": noHandwrittenIpcTypes,
        },
      },
    },
    rules: {
      // Hooks 调用顺序与依赖数组：tsc 查不出来，写错会导致闭包过期或无限渲染。
      "react-hooks/rules-of-hooks": "error",
      "react-hooks/exhaustive-deps": "error",
      // 漏写 await / 未处理的 Promise：异常会被静默吞掉。
      // 确实不需要等待时，用 `void promise` 显式标注。
      "@typescript-eslint/no-floating-promises": [
        "error",
        {
          // navigate 和同步回调的 act 虽然类型上返回 Promise，实际无需等待。
          allowForKnownSafeCalls: [
            { from: "package", name: "NavigateFunction", package: "react-router" },
            { from: "package", name: "act", package: "react" },
          ],
        },
      ],
      // 依赖方向：外壳 → 各工作台 → 共享目录。测试代码不例外，跨工作台的测试放在 src/views。
      "studio/layer-boundaries": "error",
      // 与 Rust 通信的类型来自 src/ipc/bindings.ts；手写同名类型会让 Rust 端的改动绕过 tsc。
      "studio/no-handwritten-ipc-types": "error",
      // UI 技术栈收敛（docs/plans/ui-stack-convergence.md）：组件库为 Radix + Tailwind，图标统一用 lucide。
      "no-restricted-imports": ["error", { patterns: ANTD_RESTRICTIONS }],
    },
  },
);
