import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { startTransition, use, useState } from "react";
import { afterEach, beforeEach, expect, it, vi, type MockInstance } from "vitest";
import type { WorkspaceId } from "../types";
import type { ShellState } from "./shell";
import { fakeView } from "./testing/fakeView";
import { renderShell } from "./testing/renderShell";

/* 五个工作台和外壳部件在同一个 React root 中，这里检查它们互不影响。 */

const IDS: WorkspaceId[] = ["term", "db", "redis", "es", "api"];

const log = vi.hoisted(() => ({
  renders: [] as string[],
  mounts: [] as string[],
  unmounts: [] as string[],
  toggles: [] as string[],
  documentKeydown: vi.fn(),
}));

/** 可以按需出错或挂起的工作台内容；输入框中的文字代表会话与未保存的编辑。 */
function Content({ id }: { id: WorkspaceId }) {
  const [broken, setBroken] = useState(false);
  const [pending, setPending] = useState<Promise<string> | null>(null);
  const [count, setCount] = useState(0);
  if (broken) throw new Error(`${id} 出错`);
  const loaded = pending && use(pending);
  return (
    <>
      <input aria-label="草稿" />
      <output>{`${count}${loaded ?? ""}`}</output>
      <button type="button" onClick={() => setBroken(true)}>出错</button>
      <button type="button" onClick={() => setPending(suspended.promise)}>挂起</button>
      <button type="button" onClick={() => startTransition(() => setPending(suspended.promise))}>过渡中挂起</button>
      <button type="button" onClick={() => setCount((value) => value + 1)}>更新</button>
      <button type="button" onClick={() => startTransition(() => setCount((value) => value + 1))}>过渡更新</button>
    </>
  );
}

function deferred() {
  let resolve: (value: string) => void = () => {};
  const promise = new Promise<string>((done) => { resolve = done; });
  return { promise, resolve };
}
let suspended = deferred();

function workspace(id: WorkspaceId) {
  return fakeView({
    handle: () => ({ toggleSidebar: () => { log.toggles.push(id); }, reload: async () => undefined }),
    onRender: () => { log.renders.push(id); },
    effect() {
      log.mounts.push(id);
      if (id === "db") document.addEventListener("keydown", log.documentKeydown);
      return () => {
        log.unmounts.push(id);
        document.removeEventListener("keydown", log.documentKeydown);
      };
    },
    children: <Content id={id} />,
  });
}

vi.mock("./terminal", () => ({ TerminalView: workspace("term") }));
vi.mock("./db", () => ({ DbView: workspace("db") }));
vi.mock("./redis", () => ({ RedisView: workspace("redis") }));
vi.mock("./es", () => ({ EsView: workspace("es") }));
vi.mock("./api", () => ({ ApiView: workspace("api") }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => { throw new Error("没有数据"); }), Channel: vi.fn(),
}));

const pane = (id: WorkspaceId) => document.querySelector<HTMLElement>(`.view[data-ws="${id}"]`)!;
const inPane = (id: WorkspaceId) => within(pane(id));
const press = (id: WorkspaceId, name: string) => fireEvent.click(inPane(id).getByText(name));
/** 有内容挂起时，同步的 act 不会执行后续更新，需要等待。 */
const pressAsync = (id: WorkspaceId, name: string) => act(async () => { press(id, name); });
const draft = (id: WorkspaceId) => inPane(id).getByLabelText<HTMLInputElement>("草稿");
const count = (id: WorkspaceId) => pane(id).querySelector("output")!.textContent;
const select = (id: WorkspaceId) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);
const others = (id: WorkspaceId) => IDS.filter((item) => item !== id);

let consoleError: MockInstance<typeof console.error>;
const reported = () => consoleError.mock.calls.map(([tag]) => String(tag)).filter((tag) => tag.endsWith("渲染错误]"));

async function openAll() {
  const { shell } = await renderShell({ params: "" });
  for (const id of IDS) select(id);
  await waitFor(() => expect(log.mounts).toHaveLength(IDS.length));
  for (const id of IDS) fireEvent.change(draft(id), { target: { value: `${id} 未保存` } });
  const inputs = Object.fromEntries(IDS.map((id) => [id, draft(id)]));
  const expectUntouched = (ids: WorkspaceId[]) => {
    for (const id of ids) {
      expect(draft(id), id).toBe(inputs[id]);
      expect(draft(id).value).toBe(`${id} 未保存`);
      expect(log.unmounts).not.toContain(id);
    }
  };
  log.renders.length = 0;
  return { shell, expectUntouched };
}

beforeEach(() => {
  for (const entries of [log.renders, log.mounts, log.unmounts, log.toggles]) entries.length = 0;
  log.documentKeydown.mockClear();
  suspended = deferred();
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it.each(IDS)("%s 渲染出错时只影响自身，可单独恢复，日志标明来源", async (id) => {
  const { shell, expectUntouched } = await openAll();
  select(id);
  const name = shell.store.getState().current.label;
  log.renders.length = 0;
  press(id, "出错");
  expect(inPane(id).getByRole("alert")).toHaveTextContent(`${name}工作台遇到了错误`);
  expect(reported()).toEqual([`[${name} 渲染错误]`]);
  expectUntouched(others(id));
  expect(log.renders.filter((item) => item !== id)).toEqual([]);

  // 其他工作台仍可切换和操作。
  const [other] = others(id);
  select(other);
  press(other, "更新");
  expect(count(other)).toBe("1");

  // 出错期间的操作等恢复后执行。
  select(id);
  fireEvent.click(document.querySelector("#sidebarToggleBtn")!);
  expect(log.toggles).toEqual([]);
  fireEvent.click(inPane(id).getByRole("button", { name: "重试" }));
  expect(draft(id)).toBeInTheDocument();
  expect(log.toggles).toEqual([id]);
  expectUntouched(others(id));
});

it.each<{ part: string; broken: Partial<ShellState> }>([
  // 真实部件不会收到这样的数据，用来制造渲染错误。
  { part: "顶栏", broken: { counts: { db: {} as number } } },
  { part: "全局搜索", broken: { search: "", connections: { db: [null as never] } } },
])("$part出错时工作台不受影响，并可恢复", async ({ part, broken }) => {
  const { shell, expectUntouched } = await openAll();
  const healthy = shell.store.getState();
  act(() => shell.store.setState(broken));
  const alert = screen.getByText(`${part}遇到了错误`);
  expect(alert).toHaveAttribute("role", "alert");
  expect(reported()).toEqual([`[${part} 渲染错误]`]);
  expectUntouched(IDS);
  expect(log.renders).toEqual([]);
  press("api", "更新");
  expect(count("api")).toBe("1");

  act(() => shell.store.setState(healthy));
  fireEvent.click(within(alert).getByRole("button", { name: "重试" }));
  expect(screen.queryByText(`${part}遇到了错误`)).not.toBeInTheDocument();
  expect(document.querySelectorAll("#wsNav button")).toHaveLength(IDS.length);
  expect(document.querySelector("#palMask")).not.toBeNull();
});

it("一个工作台挂起时，其他工作台不显示占位内容，仍可更新", async () => {
  const { expectUntouched } = await openAll();
  await pressAsync("api", "挂起");
  expect(inPane("api").getByRole("status")).toHaveTextContent("正在加载接口工作台");
  expect(document.querySelectorAll(".ws-loading")).toHaveLength(1);
  await act(async () => select("db"));
  await pressAsync("db", "更新");
  expect(count("db")).toBe("1");
  expectUntouched(others("api"));

  await act(async () => suspended.resolve("完成"));
  expect(count("api")).toBe("0完成");
  // 挂起期间保留原有内容，恢复后草稿还在。
  expectUntouched(IDS);
});

it("一个工作台的过渡更新挂起时，不会拖住其他工作台的更新", async () => {
  await openAll();
  await pressAsync("es", "过渡中挂起");
  expect(count("es")).toBe("0");
  expect(document.querySelector(".ws-loading")).toBeNull();
  await pressAsync("db", "更新");
  expect(count("db")).toBe("1");
  await pressAsync("db", "过渡更新");
  expect(count("db")).toBe("2");
  await act(async () => suspended.resolve("完成"));
  expect(count("es")).toBe("0完成");
});

it("只有受影响的工作台会重新渲染", async () => {
  const { shell } = await openAll();
  const rendered = (action: () => void) => {
    log.renders.length = 0;
    act(action);
    return [...log.renders].sort();
  };
  expect(rendered(() => select("db"))).toEqual(["api", "db"]);
  expect(rendered(() => select("db"))).toEqual([]);
  expect(rendered(() => shell.host("es").onCountChange(7))).toEqual([]);
  expect(document.querySelector('#wsNav [data-ws="es"] .ws-count')).toHaveTextContent("7");
  expect(rendered(() => shell.host("redis").onConnectionsChange([]))).toEqual([]);
  expect(rendered(() => shell.host("api").onEnvironmentChange({ label: "测试", title: "测试" }))).toEqual([]);
  expect(rendered(() => fireEvent.click(document.querySelector("#cmdBtn")!))).toEqual([]);
  expect(rendered(() => fireEvent.click(document.querySelector("#introBtn")!))).toEqual([]);
  // 主题影响全部工作台，各渲染一次。
  expect(rendered(() => shell.setTheme("dark"))).toEqual([...IDS].sort());
  expect(log.mounts).toHaveLength(IDS.length);
  expect(log.unmounts).toEqual([]);
});

it("工作台随外壳同时挂载时，外壳仍先收到按键", async () => {
  const { shell } = await renderShell({ params: "" });
  // 重新渲染已加载的外壳：与正式启动一样，默认工作台在首次提交时就已挂载。
  await waitFor(() => expect(log.mounts).toEqual(["db"]));
  cleanup();
  log.mounts.length = 0;
  await renderShell({ shell });
  expect(log.mounts).toEqual(["db"]);
  act(() => shell.setSearch(""));
  fireEvent.keyDown(document.body, { key: "Escape" });
  expect(shell.store.getState().search).toBeNull();
  expect(log.documentKeydown).not.toHaveBeenCalled();
  fireEvent.keyDown(document.body, { key: "Escape" });
  expect(log.documentKeydown).toHaveBeenCalledOnce();
});

it.each(["es", "api"] as const)("%s 出错而无法落盘时中止备份，恢复后可以继续", async (id) => {
  const { shell } = await openAll();
  select(id);
  press(id, "出错");
  await expect(shell.backup.export("backup.json", "abc")).rejects.toThrow("工作台正在初始化，请稍后重试。");
  fireEvent.click(inPane(id).getByRole("button", { name: "重试" }));
  // 已越过落盘步骤，由后端返回结果。
  await expect(shell.backup.export("backup.json", "abc")).rejects.toThrow("没有数据");
});
