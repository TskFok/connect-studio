import "./styles/main.css";
import tailwindStyles from "./styles/tailwind.css?inline";
import { setTheme as setTauriTheme } from "@tauri-apps/api/app";
import type { BackupMode, StartupFailure } from "./ipc/bindings";
import { getAppInfo, getStartupFailures } from "./services/backend";
import type { WorkspaceId } from "./types";
import { $, $$, $req, isEditableElement } from "./utils/dom";
import { initGlobalBackup } from "./views/backup";
import { initCommandPalette } from "./views/data";
import { createDirectoryLoader } from "./views/directory";
import { initFeatureIntro } from "./views/featureIntro";
import { WORKSPACES } from "./views/registry";
import { APP_TEMPLATE } from "./views/template";
import type { EnvironmentSummary, Theme, WorkspaceController, WorkspaceDefinition } from "./views/workspace";
import { showWorkspaceUnavailable } from "./views/workspacePanel";
import { createWorkspaceSlot, type WorkspaceSlot } from "./views/workspaceSlot";

const THEME_STORAGE_KEY = "cs.theme";
const DEFAULT_WORKSPACE: WorkspaceId = "db";
/** 没有环境概念的工作台显示的环境按钮。 */
const DEFAULT_ENVIRONMENT: EnvironmentSummary = { label: "prod", title: "当前环境：prod" };

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  return /Mac|iPhone|iPad|iPod/i.test(
    navigator.platform || navigator.userAgent,
  );
}

function isInsideXterm(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest(".xterm"));
}

function isInsideMonaco(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest(".monaco-editor"));
}

function getInitialTheme(): Theme {
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function findWorkspace(id: string | null): WorkspaceDefinition | undefined {
  // `data` 是数据库工作台的旧名称。
  return WORKSPACES.find((workspace) => workspace.id === (id === "data" ? "db" : id));
}

function updateWorkspaceBadge(workspace: WorkspaceId, count: number): void {
  const badge = $(`#wsNav [data-ws="${workspace}"] .ws-count`);
  if (!badge) return;
  badge.textContent = String(count);
  badge.toggleAttribute("data-empty", count === 0);
}

/**
 * 工具类需要覆盖同特异度的工作台样式，因此必须排在它们之后。工作台样式在首次打开时才追加到 `<head>`，
 * 放在 `<body>` 开头可以保证始终在其后，与加载先后无关。
 */
function installUtilityStyles(): void {
  const style = document.createElement("style");
  style.textContent = tailwindStyles;
  document.body.prepend(style);
}

function bootstrap(startupFailures: StartupFailure[]): void {
  const isMac = isMacPlatform();
  document.documentElement.classList.toggle(
    "is-mac-tauri", isMac && "__TAURI_INTERNALS__" in window,
  );
  const root = $req("#app");
  root.innerHTML = APP_TEMPLATE;

  /** 可用的工作台；启动失败的不在其中。 */
  const slots = new Map<WorkspaceId, WorkspaceSlot>();
  let currentWs: WorkspaceDefinition = findWorkspace(DEFAULT_WORKSPACE)!;
  const currentSlot = () => slots.get(currentWs.id);
  const mountedControllers = (): WorkspaceController[] =>
    [...slots.values()].flatMap((slot) => slot.controller() ?? []);
  const currentTheme = (): Theme => document.documentElement.dataset.theme === "dark" ? "dark" : "light";

  /* ---------- 主题 ---------- */
  const themeBtn = $req("#themeBtn");
  const themeIconUse = themeBtn.querySelector("use");

  function applyTheme(theme: Theme): void {
    document.documentElement.dataset.theme = theme;
    document.documentElement.classList.toggle("dark", theme === "dark");
    localStorage.setItem(THEME_STORAGE_KEY, theme);
    themeIconUse?.setAttribute("href", theme === "dark" ? "#i-sun" : "#i-moon");
    themeBtn.title = theme === "dark" ? "切换为浅色主题" : "切换为深色主题";
    mountedControllers().forEach((controller) => controller.setTheme(theme));
    if ("__TAURI_INTERNALS__" in window) {
      void setTauriTheme(theme).catch(() => undefined);
    }
  }

  applyTheme(getInitialTheme());
  themeBtn.addEventListener("click", () => {
    applyTheme(currentTheme() === "dark" ? "light" : "dark");
  });

  /* ---------- 顶栏环境按钮 ---------- */
  const envBtn = $req("#envBtn");
  const envLabelEl = $req("#envBtn b");
  const environments = new Map<WorkspaceId, EnvironmentSummary>();

  function syncEnvironmentButton(): void {
    const { label, title } = environments.get(currentWs.id) ?? currentWs.environment ?? DEFAULT_ENVIRONMENT;
    envLabelEl.textContent = label;
    envBtn.title = title;
  }

  envBtn.addEventListener("click", () => currentSlot()?.run((controller) => controller.openEnvironment?.()));

  /* ---------- 工作台切换 ---------- */
  function setWs(workspace: WorkspaceDefinition): void {
    currentWs = workspace;
    $$<HTMLElement>("#wsNav button").forEach((b) => {
      const isOn = b.dataset.ws === workspace.id;
      b.classList.toggle("is-on", isOn);
      if (isOn) {
        b.setAttribute("aria-current", "page");
      } else {
        b.removeAttribute("aria-current");
      }
    });
    $$<HTMLElement>(".stage > .view").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.ws === workspace.id),
    );
    slots.forEach((slot, id) => slot.controller()?.setActive(id === workspace.id));
    syncEnvironmentButton();
    currentSlot()?.open();
  }

  $$<HTMLElement>("#wsNav button").forEach((b) => {
    b.addEventListener("click", () => {
      const workspace = findWorkspace(b.dataset.ws ?? null);
      if (workspace) setWs(workspace);
    });
  });

  function openConnection(workspace: WorkspaceDefinition, connectionId?: string): void {
    setWs(workspace);
    currentSlot()?.run((controller) => {
      if (connectionId) controller.openConnection?.(connectionId);
      else controller.openConnections?.();
    });
  }

  function openSshHosts(): void {
    const workspace = WORKSPACES.find(({ providesSshHosts }) => providesSshHosts);
    if (!workspace) return;
    setWs(workspace);
    currentSlot()?.run((controller) => controller.openSshHosts?.());
  }

  /* ---------- 全局搜索 ---------- */
  const palCtrl = initCommandPalette({
    workspaces: WORKSPACES.filter(({ hasConnections }) => hasConnections).map(({ id }) => id),
    onSelect(id, connectionId) {
      const workspace = findWorkspace(id);
      if (workspace) openConnection(workspace, connectionId);
    },
  });

  const cmdBtn = $req("#cmdBtn");
  const cmdShortcut = isMac ? "⌘K" : "Ctrl K";
  $req("#cmdBtn kbd").textContent = cmdShortcut;
  cmdBtn.title = `全局搜索 (${cmdShortcut})`;
  cmdBtn.addEventListener("click", () => palCtrl.open());

  /* ---------- 工作台（启动失败的只展示原因，不加载） ---------- */
  const directory = createDirectoryLoader((id, { count, connections }) => {
    updateWorkspaceBadge(id, count);
    if (connections) palCtrl.setItems(id, connections);
  });
  /** 整体备份读写数据期间不挂载新的工作台，否则它可能读到旧数据，或在备份期间写入。 */
  let backupInProgress: Promise<void> | null = null;

  const unavailable = new Map(startupFailures.map(({ workspace, message }) => [workspace, message]));
  for (const workspace of WORKSPACES) {
    const { id } = workspace;
    const failure = unavailable.get(id);
    if (failure !== undefined) {
      showWorkspaceUnavailable(workspace, failure);
      continue;
    }
    slots.set(id, createWorkspaceSlot(workspace, {
      async whenMountable() {
        while (backupInProgress) await backupInProgress;
      },
      createHost: () => ({
        initialTheme: currentTheme(),
        initialActive: id === currentWs.id,
        onThemeChange: applyTheme,
        onCountChange(count) {
          directory.stop(id);
          updateWorkspaceBadge(id, count);
        },
        onConnectionsChange(items) {
          directory.stop(id);
          palCtrl.setItems(id, items);
        },
        onSshHostsChange() {
          for (const other of WORKSPACES) {
            const controller = slots.get(other.id)?.controller();
            if (controller) controller.refreshSshHosts?.();
            // 搜索结果中的隧道名称来自 SSH 主机。
            else if (other.hasConnections && slots.has(other.id)) void directory.refresh(other);
          }
        },
        onOpenSshHosts: openSshHosts,
        onEnvironmentChange(summary) {
          if (summary) environments.set(id, summary);
          else environments.delete(id);
          syncEnvironmentButton();
        },
      }),
    }));
  }

  /* ---------- 整体备份 ---------- */
  async function flushWorkspaces(): Promise<void | (() => void)> {
    // 有工作台停用时后端会拒绝整体备份并说明原因，无需先落盘。
    if (unavailable.size) return;
    // 先阻止挂载再落盘：未挂载的工作台没有未保存的数据。
    let allowMounting = () => {};
    backupInProgress = new Promise((resolve) => { allowMounting = resolve; });
    const results = await Promise.allSettled(
      mountedControllers().map((controller) => controller.flushBackupState?.()),
    );
    const resume = () => {
      for (const result of results) {
        if (result.status !== "fulfilled") continue;
        try {
          result.value?.();
        } catch (error) {
          console.error("恢复工作台写入失败：", error);
        }
      }
      backupInProgress = null;
      allowMounting();
    };
    const failure = results.find((result) => result.status === "rejected");
    if (!failure) return resume;
    resume();
    throw failure.reason;
  }

  async function reloadWorkspaces(mode: BackupMode, providesSshHosts: boolean): Promise<void> {
    const results = await Promise.allSettled(
      WORKSPACES
        .filter((workspace) => slots.has(workspace.id) && Boolean(workspace.providesSshHosts) === providesSshHosts)
        // 未挂载的工作台在挂载时读取导入后的数据，这里只更新它的目录。
        .map((workspace) => slots.get(workspace.id)?.controller()?.reload(mode) ?? directory.refresh(workspace)),
    );
    const failures = results.flatMap((result) => result.status === "rejected" ? [String(result.reason)] : []);
    if (failures.length) throw new Error(failures.join("；"));
  }

  const backup = initGlobalBackup({
    flush: flushWorkspaces,
    reloadTerminal: (mode) => reloadWorkspaces(mode, true),
    reloadWorkspaces: (mode) => reloadWorkspaces(mode, false),
  });

  const hostDialogs = [backup, initFeatureIntro({ isMac })];

  const toggleActiveSidebar = () => currentSlot()?.run((controller) => controller.toggleSidebar());
  $req("#sidebarToggleBtn").addEventListener("click", toggleActiveSidebar);

  /* ---------- 全局键盘快捷键 ---------- */
  // 捕获阶段先处理宿主原生弹窗，防止关闭后同一次 Escape 继续传给底层工作台。
  document.addEventListener("keydown", (e) => {
    const openDialog = hostDialogs.find((dialog) => dialog.isOpen());
    if (!openDialog || e.key !== "Escape") return;
    e.stopImmediatePropagation();
    if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    openDialog.close();
  }, true);

  document.addEventListener("keydown", (e: KeyboardEvent) => {
    if (hostDialogs.some((dialog) => dialog.isOpen()) || e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
    const key = e.key.toLowerCase();
    const inXterm = isInsideXterm(e.target);
    const inMonaco = isInsideMonaco(e.target);
    const { ownsSidebarToggle, ownsCommandPalette, passesCtrlToTerminal } = currentWs.shortcuts ?? {};

    if (e.key === "Escape") {
      // 宿主仅消费自己的遮罩，其余 Escape 留给各工作台的最上层弹窗或编辑器。
      if ($(".mask.is-on")) {
        e.preventDefault();
        e.stopImmediatePropagation();
        palCtrl.close();
      }
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "b") {
      if (ownsSidebarToggle) return;
      if (passesCtrlToTerminal) {
        // macOS 上仅 Cmd+B 折叠侧栏，完整放行 Ctrl+B 给 tmux
        if (isMac) {
          if (!e.metaKey || e.ctrlKey) return;
        } else if (inXterm && !e.shiftKey) {
          return;
        }
      }
      e.preventDefault();
      toggleActiveSidebar();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "k") {
      if ($("#palMask.is-on")) {
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      // 终端聚焦时放行 Ctrl+K；Monaco 内放行复合快捷键；有内置命令面板的工作台自行处理
      if (inXterm && e.ctrlKey && !e.metaKey) return;
      if (inXterm && !isMac) return;
      if (inMonaco) return;
      if (ownsCommandPalette) return;
      e.preventDefault();
      palCtrl.open();
      return;
    }

    const hasModalOpen = Boolean(
      document.querySelector(
        ".mask.is-on, .modal-overlay, .file-select-overlay, [role='dialog'], [role='alertdialog'], [data-radix-popper-content-wrapper]",
      ),
    );

    if (
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !hasModalOpen &&
      !inXterm &&
      !inMonaco &&
      !isEditableElement(e.target)
    ) {
      const workspace = /^[1-9]$/.test(e.key) ? WORKSPACES[Number(e.key) - 1] : undefined;
      if (workspace) setWs(workspace);
    }
  });

  /* ---------- URL 参数（兼容调试参数） ---------- */
  const q = new URLSearchParams(location.search);
  const requested = findWorkspace(q.get("ws"));
  if (requested) setWs(requested);

  const connectionsOf = findWorkspace(q.get("p"));
  if (connectionsOf?.hasConnections) openConnection(connectionsOf);

  if (q.get("new")) {
    if (!currentWs.hasConnections) setWs(findWorkspace(DEFAULT_WORKSPACE)!);
    currentSlot()?.run((controller) => controller.openNewConnection?.());
  }
  if (q.get("pal")) palCtrl.open();
  if (q.get("host")) openSshHosts();
  if (q.get("theme") === "dark" || q.get("theme") === "light") {
    applyTheme(q.get("theme") as Theme);
  }

  // 只加载当前工作台；目录查询包含它，加载失败时仍能显示数量和搜索结果。
  currentSlot()?.open();
  for (const workspace of WORKSPACES) {
    if (slots.has(workspace.id)) void directory.refresh(workspace);
  }

  /* ---------- 验证 Rust 后端连通性（静默调用） ---------- */
  void getAppInfo();
}

installUtilityStyles();
const [startupFailures] = await Promise.all([
  getStartupFailures(),
  // 默认工作台必然要用，与查询同时加载；加载失败时由工作台自己提示并重试。
  findWorkspace(DEFAULT_WORKSPACE)?.load().catch(() => undefined),
]);
bootstrap(startupFailures);
