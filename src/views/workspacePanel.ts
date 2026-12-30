import { $req } from "../utils/dom";
import { createOpenLogDirectory } from "./openLogDirectory";
import type { WorkspaceDefinition } from "./workspace";

/* 工作台尚未挂载时，由外壳在其容器内显示的内容。挂载后由 React 接管整个容器。 */

function paragraph(text: string): HTMLParagraphElement {
  const element = document.createElement("p");
  element.textContent = text;
  return element;
}

function showAlert({ root }: WorkspaceDefinition, title: string, ...content: Node[]): void {
  const panel = document.createElement("div");
  panel.className = "ws-error-boundary";
  panel.setAttribute("role", "alert");
  const heading = document.createElement("h2");
  heading.textContent = title;
  panel.append(heading, ...content);
  $req(root).replaceChildren(panel);
}

/** 在未能启动的工作台内展示原因，并在顶栏标记；导航仍可点击，便于随时查看原因。 */
export function showWorkspaceUnavailable(workspace: WorkspaceDefinition, message: string): void {
  const { id, label } = workspace;
  showAlert(
    workspace,
    `${label}工作台未能启动`,
    paragraph(message),
    paragraph("该工作台已暂时停用，已保存的数据不会被改动。解决问题后请重新启动应用。"),
    createOpenLogDirectory(),
  );
  const nav = $req<HTMLButtonElement>(`#wsNav [data-ws="${id}"]`);
  nav.dataset.unavailable = "";
  nav.title = `${label}工作台未能启动，点击查看原因`;
}

export function showWorkspaceLoading({ label, root }: WorkspaceDefinition): void {
  const status = document.createElement("div");
  status.className = "cs-sheet ws-loading";
  status.setAttribute("role", "status");
  status.textContent = `正在加载${label}工作台…`;
  $req(root).replaceChildren(status);
}

export function showWorkspaceLoadFailure(
  workspace: WorkspaceDefinition, error: unknown, onRetry: () => void,
): void {
  const button = (text: string, className: string, onClick: () => void) => {
    const element = document.createElement("button");
    element.type = "button";
    element.className = className;
    element.textContent = text;
    element.addEventListener("click", onClick);
    return element;
  };
  const actions = document.createElement("div");
  actions.className = "ws-error-boundary-actions";
  actions.append(
    button("重试", "btn primary", onRetry),
    // WebKit 会记住依赖模块的加载失败，此时重试无效，只能刷新。
    button("刷新页面", "btn", () => window.location.reload()),
  );
  showAlert(
    workspace,
    `${workspace.label}工作台加载失败`,
    paragraph(error instanceof Error ? error.message : String(error)),
    paragraph("其他工作台不受影响，已保存的数据不会被改动。如果重试无效，可刷新页面；刷新会关闭所有工作台中的会话，并丢失未保存的内容。"),
    actions,
    createOpenLogDirectory(),
  );
}
