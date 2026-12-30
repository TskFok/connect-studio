import { act, cleanup } from "@testing-library/react";
import { createElement, forwardRef, useImperativeHandle } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { mountWorkspace, type WorkspaceHost, type WorkspaceProps } from "./workspace";

interface Handle { open: (id: string) => void }

afterEach(() => { cleanup(); document.body.replaceChildren(); });

it("首次渲染完成前的操作会保留，并替换容器中的加载提示", async () => {
  document.body.innerHTML = '<div id="root"><div role="status">正在加载</div></div>';
  const open = vi.fn();
  const Workspace = forwardRef<Handle, WorkspaceProps>(function Workspace({ theme }, ref) {
    useImperativeHandle(ref, () => ({ open }), []);
    return createElement("main", null, theme);
  });
  const host = { initialTheme: "dark", initialActive: true } as WorkspaceHost;
  let mounted!: ReturnType<typeof mountWorkspace<Handle, WorkspaceProps>>;
  await act(async () => {
    mounted = mountWorkspace<Handle, WorkspaceProps>("#root", { workspace: "测试" }, Workspace, host, {});
    expect(mounted.handle()).toBeNull();
    mounted.run((handle) => handle.open("a"));
    mounted.run((handle) => handle.open("b"));
    expect(open).not.toHaveBeenCalled();
  });
  expect(open.mock.calls).toEqual([["a"], ["b"]]);
  expect(document.querySelector("#root")!.textContent).toBe("dark");

  mounted.run((handle) => handle.open("c"));
  expect(open).toHaveBeenLastCalledWith("c");
  await act(async () => mounted.controls.destroy());
});
