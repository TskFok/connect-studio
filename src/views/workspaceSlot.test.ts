import { fireEvent, waitFor } from "@testing-library/dom";
import { beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceController, WorkspaceDefinition, WorkspaceHost, WorkspaceInit } from "./workspace";
import { createWorkspaceSlot } from "./workspaceSlot";

const controller = () => ({ openConnection: vi.fn(), toggleSidebar: vi.fn() }) as unknown as WorkspaceController;
const createHost = () => ({}) as WorkspaceHost;

function workspace(load: WorkspaceDefinition["load"]): WorkspaceDefinition {
  return { id: "redis", label: "Redis", root: "#root", load, directory: async () => ({ count: 0 }) };
}

beforeEach(() => { document.body.innerHTML = '<div id="root"></div>'; });

it("多次打开只加载和挂载一次", async () => {
  const mounted = controller();
  const init = vi.fn(() => mounted);
  const load = vi.fn(async (): Promise<WorkspaceInit> => init);
  const slot = createWorkspaceSlot(workspace(load), { createHost, whenMountable: async () => {} });
  expect(load).not.toHaveBeenCalled();
  slot.open();
  slot.open();
  expect(document.querySelector('[role="status"]')?.textContent).toContain("正在加载Redis工作台");
  await waitFor(() => expect(slot.controller()).toBe(mounted));
  slot.open();
  expect(load).toHaveBeenCalledOnce();
  expect(init).toHaveBeenCalledOnce();
});

it("加载期间的操作在挂载后按顺序执行", async () => {
  const slot = createWorkspaceSlot(workspace(async () => controller), { createHost, whenMountable: async () => {} });
  const order: string[] = [];
  slot.run(() => order.push("侧栏"));
  slot.run(() => order.push("连接"));
  expect(order).toEqual([]);
  await waitFor(() => expect(slot.controller()).not.toBeNull());
  expect(order).toEqual(["侧栏", "连接"]);
  slot.run(() => order.push("立即"));
  expect(order).toEqual(["侧栏", "连接", "立即"]);
});

it("加载失败时说明原因，重试成功后继续执行之前的操作", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const load = vi.fn<WorkspaceDefinition["load"]>()
    .mockRejectedValueOnce(new Error("读取 <b>资源</b> 失败"))
    .mockResolvedValue(controller);
  const slot = createWorkspaceSlot(workspace(load), { createHost, whenMountable: async () => {} });
  const action = vi.fn();
  slot.run(action);
  await waitFor(() => expect(document.querySelector('[role="alert"]')).not.toBeNull());
  const alert = document.querySelector('[role="alert"]')!;
  expect(alert.textContent).toContain("Redis工作台加载失败");
  expect(alert.textContent).toContain("读取 <b>资源</b> 失败");
  expect(alert.textContent).toContain("刷新页面");
  expect(action).not.toHaveBeenCalled();

  fireEvent.click([...alert.querySelectorAll("button")].find((button) => button.textContent === "重试")!);
  await waitFor(() => expect(action).toHaveBeenCalledOnce());
  expect(document.querySelector('[role="alert"]')).toBeNull();
  expect(load).toHaveBeenCalledTimes(2);
  vi.restoreAllMocks();
});

it("挂载要等到允许时进行", async () => {
  let allow = () => {};
  const gate = new Promise<void>((resolve) => { allow = resolve; });
  const init = vi.fn(controller);
  const slot = createWorkspaceSlot(workspace(async () => init), { createHost, whenMountable: () => gate });
  slot.open();
  await new Promise((resolve) => setTimeout(resolve));
  expect(init).not.toHaveBeenCalled();
  allow();
  await waitFor(() => expect(init).toHaveBeenCalledOnce());
});
