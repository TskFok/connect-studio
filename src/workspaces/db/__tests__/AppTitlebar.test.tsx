import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AppTitlebar } from "../components/layout/AppTitlebar";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import type { ConnectionConfig } from "../types";

vi.mock("../services/tauriCommands");

const config = (id: string, extra: Partial<ConnectionConfig> = {}): ConnectionConfig => ({
  id,
  name: `连接 ${id}`,
  database_type: "mysql",
  host: "localhost",
  port: 3306,
  username: "root",
  ...extra,
});
const orders = { connId: "conn-orders", config: config("orders") };
const users = { connId: "conn-users", config: config("users") };

const actions = {
  switchActive: vi.fn(),
  connect: vi.fn().mockResolvedValue(undefined),
  disconnect: vi.fn().mockResolvedValue(undefined),
  showNewConnectionForm: vi.fn(),
  hideConnectionForm: vi.fn(),
};
const callbacks = {
  onOpenPalette: vi.fn(),
  onOpenShortcuts: vi.fn(),
  onShowConnections: vi.fn(),
  onShowExplorer: vi.fn(),
};

function renderTitlebar(state: Partial<ReturnType<typeof useConnectionStore.getState>> = {}) {
  useConnectionStore.setState(state);
  return render(<AppTitlebar {...callbacks} />);
}

/** 用键盘打开菜单，返回菜单元素。 */
async function openMenu() {
  const trigger = screen.getByRole("button", { name: "切换连接" });
  trigger.focus();
  fireEvent.keyDown(trigger, { key: "Enter" });
  return screen.findByRole("menu", { name: "切换连接" });
}

const itemNames = (container: HTMLElement) =>
  within(container).getAllByRole("menuitem").map((item) => item.textContent);

describe("AppTitlebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useDatabaseStore.getState().reset();
    useConnectionStore.setState({
      activeConnection: null,
      activeConnections: {},
      activeConnId: null,
      savedConnections: [],
      showConnectionForm: false,
      ...actions,
    });
  });

  it("没有任何连接时只提供管理与新建", async () => {
    renderTitlebar();
    expect(screen.getByRole("button", { name: "切换连接" })).toHaveTextContent("未连接 · 选择连接");

    const menu = await openMenu();
    expect(itemNames(menu)).toEqual(["管理所有连接", "新建连接"]);
    expect(within(menu).queryByRole("separator")).toBeNull();

    fireEvent.click(within(menu).getByRole("menuitem", { name: "管理所有连接" }));
    expect(callbacks.onShowConnections).toHaveBeenCalledOnce();
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  });

  it("按已建立、快速连接分组，标出当前连接并排除已连接的配置", async () => {
    renderTitlebar({
      activeConnection: orders,
      activeConnections: { [orders.connId]: orders, [users.connId]: users },
      activeConnId: orders.connId,
      savedConnections: [
        orders.config,
        users.config,
        ...Array.from({ length: 10 }, (_, index) => config(`s${index}`)),
      ],
    });

    const menu = await openMenu();
    expect(itemNames(within(menu).getByRole("group", { name: "已建立连接" })))
      .toEqual(["连接 orders当前", "连接 users"]);
    // 快速连接最多列 8 个
    expect(itemNames(within(menu).getByRole("group", { name: "快速连接" })))
      .toEqual(Array.from({ length: 8 }, (_, index) => `连接 s${index}`));
    expect(itemNames(menu).slice(-3)).toEqual(["管理所有连接", "新建连接", "断开当前连接"]);
  });

  it("选中菜单项执行对应操作", async () => {
    const saved = config("saved");
    renderTitlebar({
      activeConnection: orders,
      activeConnections: { [orders.connId]: orders, [users.connId]: users },
      activeConnId: orders.connId,
      savedConnections: [saved],
    });
    const choose = async (name: string) => {
      fireEvent.click(within(await openMenu()).getByRole("menuitem", { name }));
      // 菜单关闭后才会异步归还焦点，等它完成再进行下一次操作。
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "切换连接" })).toHaveFocus()
      );
    };

    await choose("连接 users");
    expect(actions.switchActive).toHaveBeenCalledWith(users.connId);
    expect(actions.hideConnectionForm).toHaveBeenCalledOnce();
    expect(callbacks.onShowExplorer).toHaveBeenCalledOnce();

    await choose("连接 saved");
    expect(actions.connect).toHaveBeenCalledWith("saved");
    expect(actions.hideConnectionForm).toHaveBeenCalledTimes(2);

    await choose("新建连接");
    expect(actions.showNewConnectionForm).toHaveBeenCalledOnce();

    await choose("断开当前连接");
    expect(actions.disconnect).toHaveBeenCalledWith(orders.connId);
  });

  it("方向键移动、回车选中，Escape 关闭后焦点回到触发按钮", async () => {
    renderTitlebar();
    let menu = await openMenu();
    const [manage, create] = within(menu).getAllByRole("menuitem");
    await waitFor(() => expect(manage).toHaveFocus());
    fireEvent.keyDown(manage!, { key: "ArrowDown" });
    await waitFor(() => expect(create).toHaveFocus());
    fireEvent.keyDown(create!, { key: "Enter" });
    expect(actions.showNewConnectionForm).toHaveBeenCalledOnce();
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    menu = await openMenu();
    fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(screen.getByRole("button", { name: "切换连接" })).toHaveFocus();
  });

  it.each([
    ["未连接", null, "连接数据库后打开 SQL 编辑器", true],
    ["MySQL", orders, "SQL 编辑器", false],
  ] as const)("%s时 SQL 按钮的提示与禁用状态", (_name, activeConnection, hint, disabled) => {
    renderTitlebar({ activeConnection });
    const button = screen.getByRole("button", { name: "SQL 编辑器" });
    expect(button).toHaveProperty("disabled", disabled);
    // 禁用的按钮不响应悬停，提示须在外层
    expect(button.parentElement).toHaveAttribute("title", hint);
  });

  it("命令面板与快捷键按钮可用，快捷键按钮带组合键提示", () => {
    renderTitlebar();
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    expect(callbacks.onOpenPalette).toHaveBeenCalledOnce();
    const shortcuts = screen.getByRole("button", { name: "快捷键" });
    expect(shortcuts.title).toMatch(/^键盘快捷键 \((⌘|Ctrl\+)\/\)$/);
    fireEvent.click(shortcuts);
    expect(callbacks.onOpenShortcuts).toHaveBeenCalledOnce();
  });
});
