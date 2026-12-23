import { commands } from "../ipc/bindings";

/** “打开日志目录”按钮。目录由后端固定，失败原因显示在按钮下方。 */
export function createOpenLogDirectory(): HTMLElement {
  const container = document.createElement("div");
  container.className = "open-logs";
  const button = document.createElement("button");
  button.type = "button";
  button.className = "btn";
  button.textContent = "打开日志目录";
  const error = document.createElement("p");
  error.setAttribute("role", "status");
  button.addEventListener("click", async () => {
    error.textContent = "";
    try {
      await commands.openLogDirectory();
    } catch (reason) {
      error.textContent = String(reason);
    }
  });
  container.append(button, error);
  return container;
}
