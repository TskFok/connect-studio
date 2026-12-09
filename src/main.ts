import "./styles/main.css";
import { setTheme as setTauriTheme } from "@tauri-apps/api/app";
import { getAppInfo } from "./services/backend";
import type { ConnFilterId, ConnSourceMode, ProtoId, WorkspaceId } from "./types";
import { $, $$, $req, clockNow, isEditableElement, toast } from "./utils/dom";
import { makeSplit } from "./utils/split";
import { initApiWorkspace } from "./views/api";
import { initDataWorkspace } from "./views/data";
import { APP_TEMPLATE } from "./views/template";
import { initTerminalWorkspace, type TerminalController } from "./views/terminal";
import type { ApiWorkspaceEnvironmentSummary } from "./workspaces/api/ApiWorkspace";

const THEME_STORAGE_KEY = "cs.theme";

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  return /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);
}

function isInsideXterm(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest(".xterm"));
}

function getInitialTheme(): "light" | "dark" {
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function bootstrap(): void {
  const root = $req("#app");
  root.innerHTML = APP_TEMPLATE;

  let termCtrl: TerminalController | null = null;

  /* ---------- 主题初始化与双向同步 ---------- */
  const themeBtn = $req("#themeBtn");
  const themeIconUse = themeBtn.querySelector("use");

  function applyTheme(theme: "light" | "dark", syncTerminal = true): void {
    document.documentElement.dataset.theme = theme;
    document.documentElement.classList.toggle("dark", theme === "dark");
    localStorage.setItem(THEME_STORAGE_KEY, theme);
    if (themeIconUse) {
      themeIconUse.setAttribute("href", theme === "dark" ? "#i-sun" : "#i-moon");
    }
    themeBtn.title = theme === "dark" ? "切换为浅色主题" : "切换为深色主题";
    if (syncTerminal) {
      termCtrl?.setTheme(theme);
    }
    if ("__TAURI_INTERNALS__" in window) {
      void setTauriTheme(theme).catch(() => undefined);
    }
  }

  const initialTheme = getInitialTheme();
  applyTheme(initialTheme, false);
  themeBtn.addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    applyTheme(next);
  });

  /* ---------- 侧边栏环境按钮与徽标联动 ---------- */
  const envBtn = $req("#envBtn");
  const envLabelEl = envBtn.querySelector("b");
  const apiBadgeEl = document.getElementById("apiEndpointBadge");
  const termBadgeEl = document.getElementById("termBadge");
  let currentWs: WorkspaceId = "data";
  let apiEnvSummary: ApiWorkspaceEnvironmentSummary = { visible: false, name: "prod" };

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

  /* ---------- 初始化三个工作台 ---------- */
  let setWs: (name: WorkspaceId) => void = () => undefined;

  const dataCtrl = initDataWorkspace({ setWs: (ws) => setWs(ws) });
  termCtrl = initTerminalWorkspace({
    initialTheme,
    onBadgeCountChange: (count) => {
      if (termBadgeEl) {
        termBadgeEl.textContent = String(count);
      }
    },
    onThemeChange: (nextTheme) => {
      applyTheme(nextTheme, false);
    },
  });
  const apiCtrl = initApiWorkspace({
    onEndpointCountChange: (count) => {
      if (apiBadgeEl) {
        apiBadgeEl.textContent = String(count);
      }
    },
    onEnvironmentSummaryChange: (summary) => {
      apiEnvSummary = summary;
      syncSidebarEnvButton();
    },
  });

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
    apiCtrl.setActive(name === "api");
    syncSidebarEnvButton();
  };

  $$<HTMLElement>("#wsNav button").forEach((b) => {
    b.addEventListener("click", () => {
      const ws = b.dataset.ws as WorkspaceId | undefined;
      if (ws) setWs(ws);
    });
  });

  envBtn.addEventListener("click", () => {
    if (currentWs === "api") {
      if (!apiCtrl.openEnvironmentQuickEdit()) {
        toast("请先在左侧项目树中点击项目或打开项目接口，再编辑环境变量");
      }
    }
  });

  /* ---------- 数据工作台分屏比例可拖拽 ---------- */
  const splitData = makeSplit(
    document.getElementById("gutterData"),
    "cs.split.data",
    38,
    16,
    84,
  );

  /* ---------- 全局键盘快捷键 ---------- */
  document.addEventListener("keydown", (e: KeyboardEvent) => {
    const key = e.key.toLowerCase();
    const inXterm = currentWs === "term" && isInsideXterm(e.target);

    if (e.key === "Escape") {
      // 终端工作台内放行 Escape（供 Vim / tmux / Radix Dialog 自行消费）
      if (currentWs === "term") {
        const hasHostOverlay = Boolean(
          $(".mask.is-on, #insp.is-on"),
        );
        if (!hasHostOverlay) return;
      }
      dataCtrl.closeDlg();
      dataCtrl.closeInspector();
      dataCtrl.closePal();
      termCtrl?.closeHostModal();
      apiCtrl.closeModals();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "b") {
      if (currentWs === "term") {
        // macOS 上仅 Cmd+B 折叠侧栏，完整放行 Ctrl+B 给 tmux
        if (isMacPlatform()) {
          if (!e.metaKey || e.ctrlKey) return;
        } else if (inXterm && !e.shiftKey) {
          return;
        }
        e.preventDefault();
        termCtrl?.toggleSidebar();
        return;
      }
      e.preventDefault();
      if (currentWs === "api") {
        apiCtrl.toggleSidebar();
      } else {
        const side = $(".stage > .view.is-on .view.is-on .side, .stage > .view.is-on > .side");
        side?.classList.toggle("is-off");
      }
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "i") {
      if (inXterm) return;
      e.preventDefault();
      dataCtrl.toggleInspector();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && key === "k") {
      // 终端聚焦时放行 Ctrl+K（如 Shell 剪切到行尾）
      if (inXterm && e.ctrlKey && !e.metaKey) return;
      if (inXterm && !isMacPlatform()) return;
      e.preventDefault();
      setWs("data");
      dataCtrl.openPal();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
      const focusActive =
        currentWs === "data" && $('[data-dview="focus"]')?.classList.contains("is-on");
      if (focusActive) {
        e.preventDefault();
        dataCtrl.runQuery(false);
      }
      return;
    }

    const hasModalOpen = Boolean(
      document.querySelector(
        ".modal-overlay, .file-select-overlay, [role='dialog'], [data-radix-popper-content-wrapper]",
      ),
    );

    if (
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !hasModalOpen &&
      !inXterm &&
      !isEditableElement(e.target)
    ) {
      if (e.key === "1") setWs("term");
      if (e.key === "2") setWs("data");
      if (e.key === "3") setWs("api");
    }
  });

  /* ---------- URL 参数（兼容原型调试参数） ---------- */
  const q = new URLSearchParams(location.search);
  const wsParam = q.get("ws") as WorkspaceId | null;
  if (wsParam) setWs(wsParam);

  const pParam = q.get("p") as ProtoId | null;
  if (pParam) {
    const defaultName =
      pParam === "db" ? "orders-db" : pParam === "redis" ? "cache" : "logs";
    dataCtrl.openProto(pParam, q.get("name") || defaultName, q.get("tunnel") !== "0");
  }
  const newParam = q.get("new") as ConnSourceMode | null;
  if (newParam) dataCtrl.openDlg(newParam);
  if (q.get("adv")) dataCtrl.openAdvanced();
  if (q.get("insp")) dataCtrl.openInspectorFirstRow();
  if (q.get("run") === "fail") {
    dataCtrl.setRun("fail", { rows: 0, ms: 3, clock: clockNow() });
  }
  if (q.get("run") === "run") {
    dataCtrl.setRun("run", { clock: clockNow() });
  }
  if (q.get("pal")) dataCtrl.openPal();
  if (q.get("host")) {
    setWs("term");
    termCtrl.openHostModal();
  }
  if (q.get("view") === "card") dataCtrl.setViewMode("card");
  if (q.get("open")) dataCtrl.setOpenGroups(q.get("open")!.split(","));
  if (q.get("sel")) dataCtrl.setSelected(q.get("sel")!.split(","));
  if (q.get("f")) dataCtrl.setFilter(q.get("f") as ConnFilterId);
  if (q.get("q")) dataCtrl.setSearch(q.get("q")!);
  if (q.get("pin") === "0") dataCtrl.setPinManual(true);
  if (q.get("pin") === "1") dataCtrl.setPinManual(false);
  if (q.get("split") && splitData) splitData.set(parseFloat(q.get("split")!));
  if (q.get("theme") === "dark" || q.get("theme") === "light") {
    applyTheme(q.get("theme") as "light" | "dark");
  }

  /* ---------- 验证 Rust 后端连通性（静默调用） ---------- */
  void getAppInfo();
}

bootstrap();
