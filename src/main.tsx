import "./styles/main.css";
import tailwindStyles from "./styles/tailwind.css?inline";
import { createRoot } from "react-dom/client";
import { renderErrorHandlers } from "./components/workspace-error-boundary/renderErrors";
import { getAppInfo, getStartupFailures } from "./services/backend";
import { $req } from "./utils/dom";
import { AppShell } from "./views/AppShell";
import { isMacPlatform } from "./views/platform";
import { WORKSPACES } from "./views/registry";
import { createShell, DEFAULT_WORKSPACE } from "./views/shell";

/**
 * 工具类需要覆盖同特异度的工作台样式，因此必须排在它们之后。工作台样式在首次打开时才追加到 `<head>`，
 * 放在 `<body>` 开头可以保证始终在其后，与加载先后无关。
 */
function installUtilityStyles(): void {
  const style = document.createElement("style");
  style.textContent = tailwindStyles;
  document.body.prepend(style);
}

installUtilityStyles();
document.documentElement.classList.toggle(
  "is-mac-tauri", isMacPlatform() && "__TAURI_INTERNALS__" in window,
);

const [startupFailures] = await Promise.all([
  getStartupFailures(),
  // 默认工作台必然要用，与查询同时加载；加载失败时由工作台自己提示并重试。
  WORKSPACES.find(({ id }) => id === DEFAULT_WORKSPACE)?.load().catch(() => undefined),
]);

const shell = createShell(startupFailures);
shell.start(new URLSearchParams(location.search));
// 整个应用唯一的 React root；工作台与外壳部件的错误隔离见 WorkspacePane 与 ShellPart。
createRoot($req("#app"), renderErrorHandlers).render(<AppShell shell={shell} />);

// 验证 Rust 后端连通性（静默调用）。
void getAppInfo();
