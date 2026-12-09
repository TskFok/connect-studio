import "./styles/main.css";
import { getAppInfo } from "./services/backend";
import type { ConnFilterId, ConnSourceMode, ProtoId, WorkspaceId } from "./types";
import { $, $$, $req, clockNow, isEditableElement } from "./utils/dom";
import { makeSplit } from "./utils/split";
import { initApiWorkspace } from "./views/api";
import { initDataWorkspace } from "./views/data";
import { APP_TEMPLATE } from "./views/template";
import { initTerminalWorkspace } from "./views/terminal";

function bootstrap(): void {
  const root = $req("#app");
  root.innerHTML = APP_TEMPLATE;

  /* ---------- 主题切换 ---------- */
  $req("#themeBtn").addEventListener("click", () => {
    const el = document.documentElement;
    el.dataset.theme = el.dataset.theme === "dark" ? "light" : "dark";
  });

  /* ---------- 工作台切换 ---------- */
  function setWs(name: WorkspaceId): void {
    $$<HTMLElement>("#wsNav button").forEach((b) =>
      b.classList.toggle("is-on", b.dataset.ws === name),
    );
    $$<HTMLElement>(".stage > .view").forEach((v) =>
      v.classList.toggle("is-on", v.dataset.ws === name),
    );
  }

  $$<HTMLElement>("#wsNav button").forEach((b) => {
    b.addEventListener("click", () => {
      const ws = b.dataset.ws as WorkspaceId | undefined;
      if (ws) setWs(ws);
    });
  });

  /* ---------- 初始化三个工作台 ---------- */
  const dataCtrl = initDataWorkspace({ setWs });
  const termCtrl = initTerminalWorkspace({
    setWs,
    openNewConnDialog: (src) => dataCtrl.openDlg(src),
  });
  initApiWorkspace();

  /* ---------- 分屏比例可拖拽 ---------- */
  const splitData = makeSplit(
    document.getElementById("gutterData"),
    "cs.split.data",
    38,
    16,
    84,
  );
  const splitApi = makeSplit(
    document.getElementById("gutterApi"),
    "cs.split.api",
    46,
    18,
    82,
  );

  /* ---------- 全局键盘快捷键 ---------- */
  document.addEventListener("keydown", (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      dataCtrl.closeDlg();
      dataCtrl.closeInspector();
      dataCtrl.closePal();
      termCtrl.closeHostModal();
      return;
    }

    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "b") {
      e.preventDefault();
      const side = $(".stage > .view.is-on .view.is-on .side, .stage > .view.is-on > .side");
      side?.classList.toggle("is-off");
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
      const focusActive = $('[data-dview="focus"]')?.classList.contains("is-on");
      if (focusActive) {
        e.preventDefault();
        dataCtrl.runQuery(false);
      }
      return;
    }

    if (!e.metaKey && !e.ctrlKey && !e.altKey && !isEditableElement(e.target)) {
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
  if (q.get("splitapi") && splitApi) splitApi.set(parseFloat(q.get("splitapi")!));
  if (q.get("theme") === "dark") document.documentElement.dataset.theme = "dark";

  /* ---------- 验证 Rust 后端连通性（静默调用） ---------- */
  void getAppInfo();
}

bootstrap();
