import { readFileSync } from "node:fs";
import path from "node:path";
import { defineConfig, type Alias } from "vite";
import react from "@vitejs/plugin-react";

/// <reference types="vitest" />

const appVersion = JSON.parse(
  readFileSync(path.resolve(import.meta.dirname, "./package.json"), "utf-8"),
).version as string;

const host = process.env.TAURI_DEV_HOST;
const isVitest = Boolean(process.env.VITEST);

const sharedAliases: Alias[] = [
  {
    find: "@",
    replacement: path.resolve(import.meta.dirname, "./src"),
  },
  {
    find: "@terminal",
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/terminal"),
  },
  {
    find: "@db",
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/db"),
  },
  {
    find: "@es",
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/es"),
  },
  {
    find: "@redis",
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/redis"),
  },
];

const monacoTestAliases: Alias[] = isVitest
  ? [
      {
        find: /^monaco-editor$/,
        replacement: path.resolve(import.meta.dirname, "./src/test/mocks/monaco-editor.ts"),
      },
      {
        find: /^monaco-editor\/esm\/vs\/editor\/editor\.api(?:\.js)?$/,
        replacement: path.resolve(import.meta.dirname, "./src/test/mocks/monaco-editor.ts"),
      },
      {
        find: /^monaco-editor\/esm\/vs\/editor\/editor\.worker\.js\?worker$/,
        replacement: path.resolve(import.meta.dirname, "./src/test/mocks/monaco-worker.ts"),
      },
      {
        find: /^monaco-editor\/esm\/vs\/editor\/(?:contrib\/[^/]+\/browser\/[^/]+|standalone\/browser\/quickAccess\/standaloneCommandsQuickAccess)\.js$/,
        replacement: path.resolve(import.meta.dirname, "./src/test/mocks/monaco-contribution.ts"),
      },
    ]
  : [];

const dbTestAliases: Alias[] = [
  {
    find: /^@monaco-editor\/react$/,
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/db/__tests__/mocks/monacoEditorReact.tsx"),
  },
  {
    find: path.resolve(import.meta.dirname, "./src/workspaces/db/components/sql/SqlEditorLazy.tsx"),
    replacement: path.resolve(import.meta.dirname, "./src/workspaces/db/__tests__/mocks/SqlEditorLazy.tsx"),
  },
];

const manualChunkPackages = [
  {
    name: "dnd",
    packages: ["@dnd-kit/core", "@dnd-kit/sortable", "@dnd-kit/utilities"],
  },
] as const;

function manualChunks(id: string) {
  const normalizedId = id.split("\\").join("/");
  for (const chunk of manualChunkPackages) {
    if (
      chunk.packages.some(
        (pkg) =>
          normalizedId.includes(`/node_modules/${pkg}/`) ||
          normalizedId.includes(`/node_modules/${pkg}.js`),
      )
    ) {
      return chunk.name;
    }
  }
}

export default defineConfig({
  define: {
    __APP_VERSION__: JSON.stringify(appVersion),
  },
  plugins: [react()],
  build: {
    // WebKit 会记住预加载失败的脚本，之后重试和刷新都不再请求。资源都在本机，预加载也没有可测出的收益。
    // 按需加载的样式不受影响，仍会先于脚本加载。
    modulePreload: false,
    // 桌面端本地打包内含共享 monaco-runtime 分包（~3.2 MB）
    chunkSizeWarningLimit: 3500,
    rollupOptions: {
      output: {
        manualChunks,
      },
    },
  },
  resolve: {
    alias: [...sharedAliases, ...monacoTestAliases],
  },
  test: {
    testTimeout: 30000,
    // Node 25 默认提供 Web Storage，Vitest 会保留同名全局属性，导致 jsdom 的存储被遮蔽。
    execArgv: ["--no-experimental-webstorage"],
    projects: [
      {
        extends: true,
        test: {
          name: "studio",
          environment: "jsdom",
          globals: true,
          include: ["src/**/*.{test,spec}.{ts,tsx}"],
          exclude: ["src/workspaces/db/**"],
          setupFiles: ["./src/test/setup.ts"],
        },
      },
      {
        extends: true,
        resolve: {
          alias: [...sharedAliases, ...dbTestAliases, ...monacoTestAliases],
        },
        test: {
          name: "db",
          environment: "jsdom",
          globals: true,
          include: ["src/workspaces/db/**/*.{test,spec}.{ts,tsx}"],
          setupFiles: ["./src/workspaces/db/__tests__/setup.ts"],
        },
      },
    ],
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
