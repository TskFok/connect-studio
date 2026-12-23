import "./styles/main.css";
import { setTheme as setTauriTheme } from "@tauri-apps/api/app";
import type { StartupFailure } from "./ipc/bindings";
import { getAppInfo, getStartupFailures } from "./services/backend";
import type { ProtoId, WorkspaceId } from "./types";
import { $, $$, $req, isEditableElement, toast } from "./utils/dom";
import { initGlobalBackup } from "./views/backup";
import { initApiWorkspace, type ApiWorkspaceController } from "./views/api";
import { initCommandPalette } from "./views/data";
import { initDbWorkspace, type DbController } from "./views/db";
import { initEsWorkspace, type EsController } from "./views/es";
import { initFeatureIntro } from "./views/featureIntro";
import { initRedisWorkspace, type RedisController } from "./views/redis";
import { APP_TEMPLATE } from "./views/template";
import {
  initTerminalWorkspace,
  type TerminalController,
} from "./views/terminal";
import { showWorkspaceUnavailable } from "./views/workspaceUnavailable";
import type { ApiWorkspaceEnvironmentSummary } from "./workspaces/api/ApiWorkspace";
// 必须位于各工作台之后：工具类需要覆盖同特异度的工作台样式。
import "./styles/tailwind.css";

const THEME_STORAGE_KEY = "cs.theme";
const VALID_WORKSPACES: readonly WorkspaceId[] = [
  "term",
  "db",
  "redis",
  "es",
  "api",
];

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

function getInitialTheme(): "light" | "dark" {
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function normalizeWorkspaceParam(raw: string | null): WorkspaceId | null {
  if (!raw) return null;
  if (raw === "data") return "db";
  return VALID_WORKSPACES.includes(raw as WorkspaceId)
    ? (raw as WorkspaceId)
    : null;
}

function updateWorkspaceBadge(badge: HTMLElement | null, count: number): void {
  if (!badge) return;
  badge.textContent = String(count);
  badge.toggleAttribute("data-empty", count === 0);
}

function bootstrap(startupFailures: StartupFailure[]): void {
  const isMac = isMacPlatform();
  document.documentElement.classList.toggle(
    "is-mac-tauri", isMac && "__TAURI_INTERNALS__" in window,
  );
  const root = $req("#app");
  root.innerHTML = APP_TEMPLATE;

  let termCtrl: TerminalController | null = null;
  let dbCtrl: DbController | null = null;
  let redisCtrl: RedisController | null = null;
  let esCtrl: EsController | null = null;
  let apiCtrl: ApiWorkspaceController | null = null;

  /* ---------- 主题初始化与双向同步 ---------- */
  const themeBtn = $req("#themeBtn");
  const themeIconUse = themeBtn.querySelector("use");

  function applyTheme(
    theme: "light" | "dark",
    syncTerminal = true,
    syncRedis = true,
    syncDb = true,
  ): void {
    document.documentElement.dataset.theme = theme;
    document.documentElement.classList.toggle("dark", theme === "dark");
    localStorage.setItem(THEME_STORAGE_KEY, theme);
    if (themeIconUse) {
      themeIconUse.setAttribute(
        "href",
        theme === "dark" ? "#i-sun" : "#i-moon",
      );
    }
    themeBtn.title = theme === "dark" ? "切换为浅色主题" : "切换为深色主题";
    if (syncTerminal) {
      termCtrl?.setTheme(theme);
    }
    if (syncDb) {
      dbCtrl?.setTheme(theme);
    }
    if (syncRedis) {
      redisCtrl?.setTheme(theme);
    }
    esCtrl?.setTheme(theme);
    if ("__TAURI_INTERNALS__" in window) {
      void setTauriTheme(theme).catch(() => undefined);
    }
  }

  const initialTheme = getInitialTheme();
  applyTheme(initialTheme, false, false, false);
  themeBtn.addEventListener("click", () => {
    const next =
      document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    applyTheme(next);
  });

  /* ---------- 顶栏环境按钮与徽标联动 ---------- */
  const envBtn = $req("#envBtn");
  const envLabelEl = envBtn.querySelector("b");
  const apiBadgeEl = document.getElementById("apiEndpointBadge");
  const termBadgeEl = document.getElementById("termBadge");
  const dbBadgeEl = document.getElementById("dbBadge");
  const redisBadgeEl = document.getElementById("redisBadge");
  const esBadgeEl = document.getElementById("esBadge");
  let currentWs: WorkspaceId = "db";
  let apiEnvSummary: ApiWorkspaceEnvironmentSummary = {
    visible: false,
    name: "prod",
  };

  function syncSidebarEnvButton(): void {
    if (!envLabelEl) return;
    if (currentWs === "api") {
      const label = apiEnvSummary.visible ? apiEnvSummary.name : "未选项目";
      envLabelEl.textContent = label;
      envBtn.title = apiEnvSummary.visible
        ? `当前环境：${label}（点击编辑环境变量）`
        : "未选项目（请先在项目树中选择项目或接口）";
    } else {
      envLabelEl.textContent = "prod";
      envBtn.title = "当前环境：prod";
    }
  }

  /* ---------- 初始化五个工作台（启动失败的只展示原因，不挂载） ---------- */
  startupFailures.forEach(showWorkspaceUnavailable);
  const unavailable = new Set<WorkspaceId>(startupFailures.map(({ workspace }) => workspace));
  let setWs: (name: WorkspaceId) => void = () => undefined;

  const palCtrl = initCommandPalette({
    onSelectDb: (connectionId) => {
      setWs("db");
      if (connectionId) {
        dbCtrl?.openConnection(connectionId);
      } else {
        dbCtrl?.openConnections();
      }
    },
    onSelectRedis: (connectionId) => {
      setWs("redis");
      if (connectionId) {
        redisCtrl?.openConnection(connectionId);
      } else {
        redisCtrl?.openConnections();
      }
    },
    onSelectEs: (connectionId) => {
      setWs("es");
      if (connectionId) {
        esCtrl?.openConnection(connectionId);
      } else {
        esCtrl?.openConnections();
      }
    },
  });

  const cmdBtn = $req("#cmdBtn");
  const cmdShortcut = isMac ? "⌘K" : "Ctrl K";
  $req("#cmdBtn kbd").textContent = cmdShortcut;
  cmdBtn.title = `全局搜索 (${cmdShortcut})`;
  cmdBtn.addEventListener("click", () => palCtrl.open("all"));

  dbCtrl = unavailable.has("db") ? null : initDbWorkspace({
    initialTheme,
    initialActive: currentWs === "db",
    onThemeChange: (nextTheme) => {
      applyTheme(nextTheme, true, true, false);
    },
    onOpenTerminalSsh: () => {
      setWs("term");
      termCtrl?.openHostModal();
    },
    onConnectionsChange: (connections) => {
      updateWorkspaceBadge(dbBadgeEl, connections.length);
      palCtrl.syncDbConnections(connections);
    },
  });

  redisCtrl = unavailable.has("redis") ? null : initRedisWorkspace({
    initialTheme,
    onThemeChange: (nextTheme) => {
      applyTheme(nextTheme, true, false, true);
    },
    onOpenTerminalSsh: () => {
      setWs("term");
      termCtrl?.openHostModal();
    },
    onConnectionsChange: (profiles) => {
      updateWorkspaceBadge(redisBadgeEl, profiles.length);
      palCtrl.syncRedisConnections(profiles);
    },
  });

  esCtrl = unavailable.has("es") ? null : initEsWorkspace({
    initialTheme,
    onOpenTerminalSsh: () => {
      setWs("term");
      termCtrl?.openHostModal();
    },
    onConnectionsChange: (connections, sshProfiles) => {
      updateWorkspaceBadge(esBadgeEl, connections.length);
      palCtrl.syncEsConnections(connections, sshProfiles);
    },
  });

  termCtrl = unavailable.has("term") ? null : initTerminalWorkspace({
    initialTheme,
    onBadgeCountChange: (count) => {
      updateWorkspaceBadge(termBadgeEl, count);
      // 终端主机增删变更后，刷新数据库、ES 与 Redis 的终端 SSH 主机列表
      dbCtrl?.refreshTerminalSshHosts();
      esCtrl?.refreshTerminalSshHosts();
      redisCtrl?.refreshTerminalSshHosts();
    },
    onThemeChange: (nextTheme) => {
      applyTheme(nextTheme, false, true, true);
    },
  });

  apiCtrl = unavailable.has("api") ? null : initApiWorkspace({
    onEndpointCountChange: (count) => {
      updateWorkspaceBadge(apiBadgeEl, count);
    },
    onEnvironmentSummaryChange: (summary) => {
      apiEnvSummary = summary;
      syncSidebarEnvButton();
    },
  });

  const backup = initGlobalBackup({
    async flush() {
      // 有工作台停用时后端会拒绝整体备份并说明原因，无需先落盘。
      if (unavailable.size) return;
      const resumeApi = await apiCtrl?.flushBackupState();
      try {
        const resumeEs = await esCtrl?.flushBackupState();
        return () => {
          try { resumeEs?.(); } finally { resumeApi?.(); }
        };
      } catch (error) {
        resumeApi?.();
        throw error;
      }
    },
    reloadTerminal: () => termCtrl?.reload(),
    async reloadWorkspaces(mode) {
      const results = await Promise.allSettled([
        dbCtrl?.reload(mode), redisCtrl?.reload(mode), esCtrl?.reload(mode), apiCtrl?.reload(mode),
      ]);
      const failures = results.flatMap((result) => result.status === "rejected" ? [String(result.reason)] : []);
      if (failures.length) throw new Error(failures.join("；"));
    },
  });

  const hostDialogs = [backup, initFeatureIntro({ isMac })];

  /* ---------- 工作台切换 ---------- */
  setWs = (name: WorkspaceId): void => {
    currentWs = name;
    $$<HTMLElement>("#wsNav button").forEach((b) => {
      const isOn = b.dataset.ws === name;
      b.classList.toggle("is-on", isOn);
      if (isOn) {
        b.setAttribute("aria-current", "page");
      } else {
        b.removeAttribute("aria-current");
      }
    });
    $$<HTMLElement>(".stage > .view").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.ws === name),
    );
    termCtrl?.setActive(name === "term");
    dbCtrl?.setActive(name === "db");
    redisCtrl?.setActive(name === "redis");
    esCtrl?.setActive(name === "es");
    apiCtrl?.setActive(name === "api");
    syncSidebarEnvButton();
  };

  $$<HTMLElement>("#wsNav button").forEach((b) => {
    b.addEventListener("click", () => {
      const ws = b.dataset.ws as WorkspaceId | undefined;
      if (ws) setWs(ws);
    });
  });

  function toggleActiveSidebar(): void {
    switch (currentWs) {
      case "term": termCtrl?.toggleSidebar(); break;
      case "db": dbCtrl?.toggleSidebar(); break;
      case "redis": redisCtrl?.toggleSidebar(); break;
      case "es": esCtrl?.toggleSidebar(); break;
      case "api": apiCtrl?.toggleSidebar(); break;
    }
  }

  $req("#sidebarToggleBtn").addEventListener("click", toggleActiveSidebar);

  envBtn.addEventListener("click", () => {
    if (currentWs === "api") {
      if (apiCtrl && !apiCtrl.openEnvironmentQuickEdit()) {
        toast("请先在左侧项目树中点击项目或打开项目接口，再编辑环境变量");
      }
    }
  });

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
    const inXterm = currentWs === "term" && isInsideXterm(e.target);
    const dbActive = currentWs === "db";
    const redisActive = currentWs === "redis";
    const esActive = currentWs === "es";
    const inMonaco = (esActive || dbActive) && isInsideMonaco(e.target);

    if (e.key === "Escape") {
      // 宿主仅消费自己的遮罩，其余 Escape 留给各工作台的最上层弹窗或编辑器。
      if ($(".mask.is-on")) {
        e.preventDefault();
        e.stopImmediatePropagation();
        palCtrl.close();
        termCtrl?.closeHostModal();
      }
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "b") {
      // ES Console 自身也监听 Cmd/Ctrl+B，由 ES 内部处理避免双触发。
      if (esActive) return;
      if (currentWs === "term") {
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
      // 终端聚焦时放行 Ctrl+K；Monaco 内放行复合快捷键；数据库与 Redis 激活时由内置命令面板消费
      if (inXterm && e.ctrlKey && !e.metaKey) return;
      if (inXterm && !isMac) return;
      if (inMonaco) return;
      if (dbActive || redisActive) return;
      e.preventDefault();
      palCtrl.open("all");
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
      if (e.key === "1") setWs("term");
      if (e.key === "2") setWs("db");
      if (e.key === "3") setWs("redis");
      if (e.key === "4") setWs("es");
      if (e.key === "5") setWs("api");
    }
  });

  /* ---------- URL 参数（兼容调试参数） ---------- */
  const q = new URLSearchParams(location.search);
  const wsParam = normalizeWorkspaceParam(q.get("ws"));
  if (wsParam) setWs(wsParam);

  const pParam = q.get("p") as ProtoId | null;
  if (pParam === "db") {
    setWs("db");
    dbCtrl?.openConnections();
  } else if (pParam === "redis") {
    setWs("redis");
    redisCtrl?.openConnections();
  } else if (pParam === "es") {
    setWs("es");
    esCtrl?.openConnections();
  }

  if (q.get("new")) {
    if ((currentWs as WorkspaceId) === "redis") {
      redisCtrl?.openNewConnection();
    } else if ((currentWs as WorkspaceId) === "es") {
      esCtrl?.openNewConnection();
    } else {
      setWs("db");
      dbCtrl?.openNewConnection();
    }
  }
  if (q.get("pal")) palCtrl.open("all");
  if (q.get("host")) {
    setWs("term");
    termCtrl?.openHostModal();
  }
  if (q.get("theme") === "dark" || q.get("theme") === "light") {
    applyTheme(q.get("theme") as "light" | "dark");
  }

  /* ---------- 验证 Rust 后端连通性（静默调用） ---------- */
  void getAppInfo();
}

bootstrap(await getStartupFailures());
