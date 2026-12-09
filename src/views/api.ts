import { $$, $req, toast } from "../utils/dom";

export function initApiWorkspace(): void {
  // Sidebar collection item selection
  $$<HTMLElement>("#apiSidebarList .sitem").forEach((item) => {
    item.addEventListener("click", () => {
      $$<HTMLElement>("#apiSidebarList .sitem").forEach((x) =>
        x.classList.remove("is-on"),
      );
      item.classList.add("is-on");
    });
  });

  // Request subtabs (Params / Auth / Headers / Body / Tests / 文档)
  $$<HTMLElement>("#apiTabs button").forEach((btn) => {
    btn.addEventListener("click", () => {
      $$<HTMLElement>("#apiTabs button").forEach((x) => x.classList.remove("is-on"));
      btn.classList.add("is-on");
    });
  });

  // Response view tabs (Body / Headers / Cookie / 时间线)
  $$<HTMLElement>("#apiRespSeg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      $$<HTMLElement>("#apiRespSeg button").forEach((x) =>
        x.classList.remove("is-on"),
      );
      btn.classList.add("is-on");
    });
  });

  // Placeholder send button feedback
  $req("#apiSendBtn").addEventListener("click", () => {
    toast("接口发送功能将在后续接入");
  });
}
