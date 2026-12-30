import { act, render } from "@testing-library/react";
import type { StartupFailure } from "../../ipc/bindings";
import { renderErrorHandlers } from "../../components/workspace-error-boundary/renderErrors";
import { AppShell } from "../AppShell";
import { createShell, type Shell } from "../shell";

// 未捕获的错误由 render 直接抛出，不需要传入。
const { onCaughtError, onRecoverableError } = renderErrorHandlers;

/** jsdom 未实现原生弹窗的方法；关闭时与浏览器一样派发 close 事件。 */
export function stubDialogMethods(): void {
  Object.assign(HTMLDialogElement.prototype, {
    showModal(this: HTMLDialogElement) { this.open = true; },
    close(this: HTMLDialogElement) {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
}

/** 渲染完整的外壳，错误上报与正式入口一致。未传入 params 时不启动，因此不加载任何工作台。 */
export async function renderShell({ params, failures = [], shell = createShell(failures) }: {
  params?: string;
  failures?: StartupFailure[];
  shell?: Shell;
} = {}) {
  stubDialogMethods();
  const view = render(<AppShell shell={shell} />, { onCaughtError, onRecoverableError });
  if (params !== undefined) await act(async () => shell.start(new URLSearchParams(params)));
  return { shell, ...view };
}
