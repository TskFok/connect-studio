import type { StartupFailure } from "../ipc/bindings";
import type { WorkspaceId } from "../types";
import { $req } from "../utils/dom";
import { createOpenLogDirectory } from "./openLogDirectory";

const WORKSPACE_MOUNTS: Record<WorkspaceId, { label: string; root: string }> = {
  term: { label: "终端", root: "#terminalWorkspaceRoot" },
  db: { label: "数据库", root: "#dbWorkspaceRoot" },
  redis: { label: "Redis", root: "#redisWorkspaceRoot" },
  es: { label: "Elasticsearch", root: "#esWorkspaceRoot" },
  api: { label: "接口", root: "#apiWorkspaceRoot" },
};

/** 在未能启动的工作台内展示原因，并在顶栏标记；导航仍可点击，便于随时查看原因。 */
export function showWorkspaceUnavailable({ workspace, message }: StartupFailure): void {
  const { label, root } = WORKSPACE_MOUNTS[workspace];
  const panel = document.createElement("div");
  panel.className = "ws-error-boundary";
  panel.setAttribute("role", "alert");
  const title = document.createElement("h2");
  title.textContent = `${label}工作台未能启动`;
  const reason = document.createElement("p");
  reason.textContent = message;
  const hint = document.createElement("p");
  hint.textContent = "该工作台已暂时停用，已保存的数据不会被改动。解决问题后请重新启动应用。";
  panel.append(title, reason, hint, createOpenLogDirectory());
  $req(root).replaceChildren(panel);

  const nav = $req<HTMLButtonElement>(`#wsNav [data-ws="${workspace}"]`);
  nav.dataset.unavailable = "";
  nav.title = `${label}工作台未能启动，点击查看原因`;
}
