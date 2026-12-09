import "./styles/main.css";
import { setTheme as setTauriTheme } from "@tauri-apps/api/app";
import { getAppInfo } from "./services/backend";
import type { ConnFilterId, ConnSourceMode, ProtoId, WorkspaceId } from "./types";
import { $, $$, $req, clockNow, isEditableElement, toast } from "./utils/dom";
import { makeSplit } from "./utils/split";
import { initApiWorkspace } from "./views/api";
import { initDataWorkspace } from "./views/data";
import { APP_TEMPLATE } from "./views/template";
import { initTerminalWorkspace } from "./views/terminal";
import type { ApiWorkspaceEnvironmentSummary } from "./workspaces/api/ApiWorkspace";

const THEME_STORAGE_KEY = "cs.theme";

function getInitialTheme(): "light" | "dark" {
  const stored = localStorage.getItem(THEME_STORAGE_KEY);
  if (stored === "light" || stored === "dark") return stored;
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function applyTheme(theme: "light" | "dark"): void {
  document.documentElement.dataset.theme = theme;
  localStorage.setItem(THEME_STORAGE_KEY, theme);
  if ("__TAURI_INTERNALS__" in window) {
    void setTauriTheme(theme).catch(() => undefined);
  }
}

function bootstrap(): void {
  const root = $req("#app");
  root.innerHTML = APP_TEMPLATE;

  /* ---------- 主题初始化与切换 ---------- */
  applyTheme(getInitialTheme());
  $req("#themeBtn").addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    applyTheme(next);
  });

  /* ---------- 顶栏环境按钮联动 ---------- */
  const envBtn = $req("#envBtn");
  const envLabelEl = envBtn.querySelector("b");
  const apiBadgeEl = document.getElementById("apiEndpointBadge");
  let currentWs: WorkspaceId = "data";
  let apiEnvSummary: ApiWorkspaceEnvironmentSummary = { visible: false, name: "prod" };

  function syncTopbarEnvButton(): void {
    if (!envLabelEl) return;
    if (currentWs === "api") {
      envLabelEl.textContent = apiEnvSummary.visible ? apiEnvSummary.name : "未选项目";
    } else {
      envLabelEl.textContent = "prod";
    }
  }

  /* ---------- 初始化三个工作台 ---------- */
  let setWs: (name: WorkspaceId) => void = () => undefined;

  const dataCtrl = initDataWorkspace({ setWs: (ws) => setWs(ws) });
  const termCtrl = initTerminalWorkspace({
    setWs: (ws) => setWs(ws),
    openNewConnDialog: (src) => dataCtrl.openDlg(src),
  });
  const apiCtrl = initApiWorkspace({
    onEndpointCountChange: (count) => {
      if (apiBadgeEl) {
        apiBadgeEl.textContent = String(count);
      }
    },
    onEnvironmentSummaryChange: (summary) => {
      apiEnvSummary = summary;
      syncTopbarEnvButton();
    },
  });

  /* ---------- 工作台切换 ---------- */
  setWs = (name: WorkspaceId): void => {
    currentWs = name;
    $$<HTMLElement>("#wsNav button").forEach((b) =>
      b.classList.toggle("is-on", b.dataset.ws === name),
    );
    $$<HTMLElement>(".stage > .view").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.ws === name),
    );
    apiCtrl.setActive(name === "api");
    syncTopbarEnvButton();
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
    if (e.key === "Escape") {
      dataCtrl.closeDlg();
      dataCtrl.closeInspector();
      dataCtrl.closePal();
      termCtrl.closeHostModal();
      apiCtrl.closeModals();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "b") {
      e.preventDefault();
      if (currentWs === "api") {
        apiCtrl.toggleSidebar();
      } else {
        const side = $(".stage > .view.is-on .view.is-on .side, .stage > .view.is-on > .side");
        side?.classList.toggle("is-off");
      }
      return;
    }

    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "i") {
      e.preventDefault();
      dataCtrl.toggleInspector();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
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

    const hasApiModalOpen = Boolean(
      document.querySelector(".modal-overlay, .file-select-overlay"),
    );

    if (
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !hasApiModalOpen &&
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
  if (q.get("host")) termCtrl.openHostModal();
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
