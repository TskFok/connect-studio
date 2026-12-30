import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceDefinition, WorkspaceHandle, WorkspaceView } from "./workspace";
import { createWorkspaceSlot, type SlotState } from "./workspaceSlot";

const View: WorkspaceView = () => null;
const handle = () => ({ openConnection: vi.fn(), toggleSidebar: vi.fn() }) as unknown as WorkspaceHandle;

let states: SlotState[] = [];
const lastState = () => states.at(-1);

function createSlot(load: WorkspaceDefinition["load"], whenMountable = async () => {}) {
  const workspace: WorkspaceDefinition = { id: "redis", label: "Redis", load, directory: async () => ({ count: 0 }) };
  return createWorkspaceSlot(workspace, { onStateChange: (state) => { states.push(state); }, whenMountable });
}

beforeEach(() => { states = []; });
afterEach(() => { vi.restoreAllMocks(); });

it("多次打开只加载和挂载一次", async () => {
  const load = vi.fn(async () => View);
  const slot = createSlot(load);
  expect(load).not.toHaveBeenCalled();
  slot.open();
  slot.open();
  expect(states).toEqual([{ status: "loading" }]);
  expect(slot.mounted()).toBe(false);
  await vi.waitFor(() => expect(lastState()).toEqual({ status: "mounted", View }));
  expect(slot.mounted()).toBe(true);
  slot.open();
  expect(load).toHaveBeenCalledOnce();
  expect(states).toHaveLength(2);
});

it("渲染完成前的操作会保留并按顺序执行，之后立即执行", async () => {
  const slot = createSlot(async () => View);
  const order: string[] = [];
  slot.run(() => order.push("侧栏"));
  await vi.waitFor(() => expect(slot.mounted()).toBe(true));
  slot.run(() => order.push("连接"));
  expect(order).toEqual([]);
  const mounted = handle();
  slot.attach(mounted);
  expect(slot.handle()).toBe(mounted);
  expect(order).toEqual(["侧栏", "连接"]);
  slot.run(() => order.push("立即"));
  expect(order).toEqual(["侧栏", "连接", "立即"]);
});

it("界面出错期间的操作等恢复后执行，不会重新加载", async () => {
  const load = vi.fn(async () => View);
  const slot = createSlot(load);
  slot.open();
  await vi.waitFor(() => expect(slot.mounted()).toBe(true));
  slot.attach(handle());
  slot.attach(null);
  const action = vi.fn();
  slot.run(action);
  expect(action).not.toHaveBeenCalled();
  const recovered = handle();
  slot.attach(recovered);
  expect(action).toHaveBeenCalledExactlyOnceWith(recovered);
  expect(load).toHaveBeenCalledOnce();
});

it("加载失败后可以重试，成功后继续执行之前的操作", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const error = new Error("读取资源失败");
  const load = vi.fn<WorkspaceDefinition["load"]>().mockRejectedValueOnce(error).mockResolvedValue(View);
  const slot = createSlot(load);
  const action = vi.fn();
  slot.run(action);
  await vi.waitFor(() => expect(lastState()).toEqual({ status: "failed", error }));
  slot.open();
  await vi.waitFor(() => expect(slot.mounted()).toBe(true));
  slot.attach(handle());
  expect(action).toHaveBeenCalledOnce();
  expect(load).toHaveBeenCalledTimes(2);
});

it("挂载要等到允许时进行", async () => {
  let allow = () => {};
  const gate = new Promise<void>((resolve) => { allow = resolve; });
  const slot = createSlot(async () => View, () => gate);
  slot.open();
  await new Promise((resolve) => setTimeout(resolve));
  expect(lastState()).toEqual({ status: "loading" });
  allow();
  await vi.waitFor(() => expect(slot.mounted()).toBe(true));
});
