import { Profiler } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import { useSettingsStore } from "../stores/settingsStore";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands");
// 隔离 App 根订阅：子面板有各自独立的 store 订阅，不能将它们的提交计入 App。
// 保留真实 App、事件 hook、stores、外壳布局及全局加载条。
vi.mock("../components/connection/ConnectionList", () => ({
  ConnectionList: () => null,
}));
vi.mock("../components/connection/DbConnectionHub", () => ({
  DbConnectionHub: () => null,
}));
vi.mock("../components/connection/ConnectionForm", () => ({
  ConnectionForm: () => null,
}));
vi.mock("../components/database/DatabaseTree", () => ({
  DatabaseTree: () => null,
}));
vi.mock("../components/database/DatabaseOverview", () => ({
  DatabaseOverview: () => null,
}));
vi.mock("../components/table/TableContent", () => ({
  TableContent: () => null,
}));
vi.mock("../components/table/TableTabsBar", () => ({
  TableTabsBar: () => null,
}));
vi.mock("../components/sql/SqlEditorLazy", () => ({ SqlEditor: () => null }));
vi.mock("../components/common/ShortcutsHelpModal", () => ({
  ShortcutsHelpModal: () => null,
}));
vi.mock("../components/common/IdleTimeoutSetting", () => ({
  IdleTimeoutSetting: () => null,
}));
vi.mock("../components/databaseCompare/DatabaseCompareModal", () => ({
  DatabaseCompareModal: () => null,
}));

async function mountApp() {
  const onRender = vi.fn();
  const view = render(
    <Profiler id="app" onRender={onRender}>
      <App />
    </Profiler>
  );
  await act(async () => {});
  onRender.mockClear();
  const storage = vi.spyOn(Storage.prototype, "setItem");
  const settingsWrites = () =>
    storage.mock.calls.filter(
      ([key], i) => storage.mock.contexts[i] === localStorage && key === "db-connect-settings"
    );
  return { ...view, onRender, settingsWrites };
}

/** 状态在 act 结束时才提交，分段推进才能走完“标记关闭 → 退场动画 → 移除”。 */
async function settle() {
  for (let i = 0; i < 4; i++) {
    await act(() => vi.advanceTimersByTimeAsync(500));
  }
}

describe("App 根订阅和侧栏拖动", () => {
  beforeEach(() => {
    vi.mocked(api.listSavedConnections).mockResolvedValue([]);
    vi.mocked(api.forceDisconnect).mockReset();
    useConnectionStore.setState({
      activeConnection: null,
      activeConnId: null,
      activeConnections: {},
      showConnectionForm: false,
      loading: false,
      error: null,
      errorConnId: null,
      editingConnection: null,
    });
    useDatabaseStore.getState().reset();
    useSettingsStore.setState({
      sidebarWidth: 280,
      listTableSettings: {},
      windowBounds: null,
    });
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it.each(["列设置", "窗口尺寸"])("未消费的%s变化不提交 App", async (kind) => {
    const { onRender } = await mountApp();
    act(() => {
      if (kind === "列设置")
        useSettingsStore
          .getState()
          .setListTableColumnWidth("list", "name", 240);
      else
        useSettingsStore
          .getState()
          .setWindowBounds({
            width: 1000,
            height: 800,
            x: 0,
            y: 0,
            maximized: false,
          });
    });
    expect(onRender).not.toHaveBeenCalled();
  });

  it("未消费的连接编辑状态不提交 App", async () => {
    const { onRender } = await mountApp();
    act(() =>
      useConnectionStore.setState({
        editingConnection: {
          id: "saved",
          name: "编辑中",
          host: "localhost",
          port: 3306,
          username: "root",
          database_type: "mysql",
        },
      })
    );
    expect(onRender).not.toHaveBeenCalled();
  });

  it("在侧栏切换视图，并从画布头部恢复已打开的 SQL 标签", async () => {
    const { container } = await mountApp();
    const sqlButton = screen.getByRole("button", { name: "SQL 编辑器" });
    const explorer = screen.getByRole("button", { name: "对象浏览器" });
    const connections = screen.getByRole("button", { name: "连接管理" });
    const sheet = container.querySelector(".cs-sheet");

    expect(sqlButton.closest("header")?.parentElement).toBe(sheet);
    expect(sheet?.querySelector("footer")).toContainElement(
      screen.getByRole("button", { name: "数据库对比" })
    );
    expect(container.querySelector(".db-icon-rail")).toBeNull();
    expect(sqlButton).toBeDisabled();
    expect(explorer).toBeDisabled();
    expect(connections).toHaveAttribute("aria-pressed", "true");

    act(() => {
      const connection = {
        connId: "conn-sql",
        config: { name: "SQL 测试", host: "localhost", port: 3306, username: "root" },
      };
      useConnectionStore.setState({ activeConnection: connection, activeConnId: connection.connId });
    });
    fireEvent.click(connections);
    expect(connections).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(sqlButton);
    expect(explorer).toHaveAttribute("aria-pressed", "true");
    expect(useDatabaseStore.getState().openTabs).toHaveLength(1);

    act(() => useDatabaseStore.setState({ viewMode: "overview" }));
    fireEvent.click(sqlButton);
    expect(useDatabaseStore.getState().viewMode).toBe("tab");
    expect(useDatabaseStore.getState().openTabs).toHaveLength(1);
  });

  it("连接加载和错误仍更新展示", async () => {
    const { container } = await mountApp();
    act(() => useConnectionStore.setState({ loading: true }));
    expect(container.querySelector(".global-loading-bar")).not.toBeNull();
    act(() =>
      useConnectionStore.setState({ error: "测试连接失败", loading: false })
    );
    expect(container.querySelector(".global-loading-bar")).toBeNull();
    expect(await screen.findByText("测试连接失败")).toBeInTheDocument();
    expect(useConnectionStore.getState().error).toBeNull();
  });

  it("连接错误完整展示多行详情、限制提示尺寸且不会自动消失", async () => {
    await mountApp();
    vi.useFakeTimers();
    const error =
      "SSH 主机密钥不匹配\nHost key verification failed.\nSHA256:" +
      "a".repeat(16_384);

    act(() => useConnectionStore.setState({ error }));
    await act(async () => vi.advanceTimersByTime(0));

    const details = screen.getByText(error, { normalizer: (value) => value });
    expect(details).toHaveClass(
      "whitespace-pre-wrap",
      "[overflow-wrap:anywhere]",
      "overflow-y-auto",
      "max-h-[min(360px,50vh)]"
    );
    expect(useConnectionStore.getState().error).toBeNull();

    await act(async () => vi.advanceTimersByTime(60_000));
    expect(details).toBeInTheDocument();
  });

  it.each(["Connection refused", "Connection reset by peer"])(
    "连接 B 的 SSH 建连失败（%s）时保留活跃连接 A",
    async (detail) => {
      const connectionA = {
        connId: "conn-a",
        config: {
          name: "连接 A",
          host: "database-a.internal",
          port: 3306,
          username: "root",
        },
      };
      useConnectionStore.setState({
        activeConnections: { "conn-a": connectionA },
        activeConnId: "conn-a",
        activeConnection: connectionA,
      });
      const error =
        "SSH 进程已退出，本地转发未就绪 (退出码: 255)\n\nOpenSSH 错误详情:\n" +
        detail;
      vi.mocked(api.connect).mockRejectedValueOnce(error);
      await mountApp();

      await act(async () => {
        await useConnectionStore.getState().connect({
          name: "连接 B",
          host: "database-b.internal",
          port: 3306,
          username: "root",
          ssh: { host: "jump-b.example.com", port: 22, username: "deploy" },
        });
      });

      expect(useConnectionStore.getState().activeConnId).toBe("conn-a");
      expect(useConnectionStore.getState().activeConnections["conn-a"]).toEqual(
        connectionA
      );
      expect(api.forceDisconnect).not.toHaveBeenCalled();
      expect(
        screen.getByText(error, { normalizer: (value) => value })
      ).toBeInTheDocument();
    }
  );

  it("新连接被拒绝时照常提示，不清理正在使用的连接", async () => {
    const connectionA = {
      connId: "conn-a",
      config: { name: "A", host: "a", port: 3306, username: "root" },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-a": connectionA },
      activeConnId: "conn-a",
      activeConnection: connectionA,
    });
    const error =
      "连接 MySQL 失败: Input/output error: Connection refused (os error 61)";
    vi.mocked(api.connect).mockRejectedValueOnce(error);
    await mountApp();

    await act(async () => {
      await useConnectionStore
        .getState()
        .connect({ name: "X", host: "x", port: 3306, username: "root" });
    });

    expect(screen.getByText(error)).toBeInTheDocument();
    expect(api.forceDisconnect).not.toHaveBeenCalled();
    expect(useConnectionStore.getState().activeConnId).toBe("conn-a");
  });

  it("断线错误属于非当前连接时只清理该连接", async () => {
    const [connectionA, connectionB] = ["a", "b"].map((name) => ({
      connId: `conn-${name}`,
      config: { name, host: name, port: 3306, username: "root" },
    }));
    useConnectionStore.setState({
      activeConnections: { "conn-a": connectionA, "conn-b": connectionB },
      activeConnId: "conn-a",
      activeConnection: connectionA,
    });
    vi.mocked(api.forceDisconnect).mockResolvedValue(undefined);
    vi.mocked(api.disconnect).mockRejectedValueOnce("Broken pipe (os error 32)");
    await mountApp();

    await act(async () => {
      await useConnectionStore.getState().disconnect("conn-b");
    });

    expect(api.forceDisconnect).toHaveBeenCalledExactlyOnceWith("conn-b");
    expect(useConnectionStore.getState().activeConnId).toBe("conn-a");
    expect(Object.keys(useConnectionStore.getState().activeConnections)).toEqual(
      ["conn-a"]
    );
  });

  it("活跃会话真正断开时仍清理当前连接", async () => {
    const connection = {
      connId: "conn-dead",
      config: {
        name: "已断开的连接",
        host: "database.internal",
        port: 3306,
        username: "root",
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-dead": connection },
      activeConnId: "conn-dead",
      activeConnection: connection,
    });
    vi.mocked(api.forceDisconnect).mockResolvedValue(undefined);
    await mountApp();

    await act(async () => {
      useConnectionStore.setState({
        error: "获取连接失败: Connection reset by peer (os error 54)",
        errorConnId: "conn-dead",
      });
    });

    expect(api.forceDisconnect).toHaveBeenCalledExactlyOnceWith("conn-dead");
    expect(useConnectionStore.getState().activeConnId).toBeNull();
    expect(useConnectionStore.getState().activeConnection).toBeNull();
    expect(useConnectionStore.getState().activeConnections).toEqual({});
  });

  it("短报错 8 秒后自动消失，长报错停留到手动关闭且不重复堆叠", async () => {
    const short = "连接 MySQL 失败: Connection refused";
    const long = `连接 SQL Server 失败: ${"服务器证书未通过校验，".repeat(12)}`;
    await mountApp();
    vi.useFakeTimers();
    const showError = (error: string) =>
      act(async () => {
        useConnectionStore.setState({ error, errorConnId: null });
        await vi.advanceTimersByTimeAsync(100);
      });

    await showError(short);
    expect(screen.getByText(short)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "关闭提示" })).toBeNull();
    await act(() => vi.advanceTimersByTimeAsync(7_000));
    expect(screen.getByText(short)).toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2_000));
    expect(screen.queryByText(short)).toBeNull();

    await showError(long);
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    await showError(long);
    expect(screen.getAllByText(long)).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(screen.queryByText(long)).toBeNull();

    // 关闭后再次失败仍要重新提示。
    await showError(long);
    expect(screen.getByText(long)).toBeInTheDocument();
  });

  it.each([
    [
      "最长的登录报错",
      "连接 PostgreSQL 失败: 服务器的 pg_hba.conf 不允许该账号从当前主机连接；若服务器要求加密，请勾选「使用 SSL / TLS」",
      false,
    ],
    [
      "MySQL 5.7 加密方式过旧的报错",
      "连接 MySQL 失败: 服务器的加密方式过旧，无法建立加密连接，常见于 MySQL 5.7。请升级 MySQL，或取消勾选「使用 SSL / TLS」并改用 SSH 隧道",
      true,
    ],
    [
      "最短的证书报错",
      "连接 MySQL 失败: 服务器证书未通过校验：证书已过期。请为服务器安装受信任的证书；自有 CA 签发的证书可选 VERIFY_CA 并填写 CA 证书；仅在可信内网调试时，可选「加密但不校验证书」",
      true,
    ],
    ["80 字的报错", "错".repeat(80), false],
    ["81 字的报错", "错".repeat(81), true],
  ])("%s按长度决定是否停留", async (_name, error, stays) => {
    await mountApp();
    vi.useFakeTimers();
    await act(async () => {
      useConnectionStore.setState({ error, errorConnId: null });
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(screen.getByText(error)).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(9_000));
    await settle();

    expect(screen.queryAllByText(error)).toHaveLength(stays ? 1 : 0);
    expect(
      screen.queryAllByRole("button", { name: "关闭提示" })
    ).toHaveLength(stays ? 1 : 0);
  });

  it("再次连接时关掉之前的长报错，立即再次失败的相同报错仍会显示", async () => {
    const long = `服务器证书未通过校验：${"请安装受信任的证书；".repeat(12)}`;
    const config = {
      name: "测试库",
      host: "database.internal",
      port: 1433,
      username: "sa",
    };
    await mountApp();
    vi.useFakeTimers();

    vi.mocked(api.connect).mockRejectedValue(long);
    await act(() => useConnectionStore.getState().connect(config));
    await settle();
    expect(screen.getAllByText(long)).toHaveLength(1);

    // 第二次失败发生在旧提示退场途中。
    let failAgain!: (error: string) => void;
    vi.mocked(api.connect).mockReturnValue(
      new Promise((_, reject) => (failAgain = reject))
    );
    let retry!: Promise<void>;
    act(() => {
      retry = useConnectionStore.getState().connect(config);
    });
    await act(() => vi.advanceTimersByTimeAsync(50));
    await act(async () => {
      failAgain(long);
      await retry;
    });
    await settle();
    expect(screen.getAllByText(long)).toHaveLength(1);

    let finish!: (connId: string) => void;
    vi.mocked(api.connect).mockReturnValue(
      new Promise((resolve) => (finish = resolve))
    );
    vi.mocked(api.getSessionInfoCached).mockRejectedValue("未提供");
    let pending!: Promise<void>;
    act(() => {
      pending = useConnectionStore.getState().connect(config);
    });
    await settle();
    expect(screen.queryByText(long)).toBeNull();

    // 连接期间弹出的报错与本次连接无关，连接成功后仍要保留。
    const unrelated = `保存分组失败：${"磁盘空间不足，".repeat(20)}`;
    act(() => useConnectionStore.setState({ error: unrelated }));
    await settle();
    await act(async () => {
      finish("conn-new");
      await pending;
    });
    await settle();
    expect(useConnectionStore.getState().activeConnId).toBe("conn-new");
    expect(screen.getByText(unrelated)).toBeInTheDocument();
  });

  it("打开编辑表单时关掉之前的长报错，载入失败时保留", async () => {
    const long = `服务器证书未通过校验：${"请安装受信任的证书；".repeat(12)}`;
    const { showEditConnectionForm, hideConnectionForm } =
      useConnectionStore.getState();
    await mountApp();
    vi.useFakeTimers();
    const showLongError = async () => {
      act(() => useConnectionStore.setState({ error: long }));
      await settle();
      expect(screen.getAllByText(long)).toHaveLength(1);
    };
    await showLongError();

    vi.mocked(api.getDecryptedConnection).mockRejectedValueOnce("读取失败");
    await act(() => showEditConnectionForm("saved"));
    await settle();
    expect(screen.getByText("读取失败")).toBeInTheDocument();
    expect(screen.getByText(long)).toBeInTheDocument();

    vi.mocked(api.getDecryptedConnection).mockResolvedValue({
      id: "saved",
      name: "测试库",
      host: "database.internal",
      port: 1433,
      username: "sa",
    });
    await act(() => showEditConnectionForm("saved"));
    await settle();
    expect(useConnectionStore.getState().showConnectionForm).toBe(true);
    expect(screen.queryByText(long)).toBeNull();

    // 表单打开期间和关闭表单时，新的长报错都要保留；再次编辑才关闭。
    await showLongError();
    act(() => hideConnectionForm());
    await settle();
    expect(screen.getByText(long)).toBeInTheDocument();
    await act(() => showEditConnectionForm("saved"));
    await settle();
    expect(screen.queryByText(long)).toBeNull();
  });

  it("打开新建表单时关掉之前的长报错，从编辑切换到新建时也关掉", async () => {
    const long = `服务器证书未通过校验：${"请安装受信任的证书；".repeat(12)}`;
    const { showNewConnectionForm, showEditConnectionForm, hideConnectionForm } =
      useConnectionStore.getState();
    await mountApp();
    vi.useFakeTimers();
    const showLongError = async () => {
      act(() => useConnectionStore.setState({ error: long }));
      await settle();
      expect(screen.getAllByText(long)).toHaveLength(1);
    };

    await showLongError();
    act(() => showNewConnectionForm());
    await settle();
    expect(screen.queryByText(long)).toBeNull();

    // 新建表单打开期间和关闭表单时，新的长报错都要保留。
    await showLongError();
    act(() => hideConnectionForm());
    await settle();
    expect(screen.getByText(long)).toBeInTheDocument();

    vi.mocked(api.getDecryptedConnection).mockResolvedValue({
      id: "saved",
      name: "测试库",
      host: "database.internal",
      port: 1433,
      username: "sa",
    });
    await act(() => showEditConnectionForm("saved"));
    await settle();
    await showLongError();
    act(() => showNewConnectionForm());
    await settle();
    expect(screen.queryByText(long)).toBeNull();
  });

  it("100 次同帧移动预览不提交 App，松手只写一次真实 persist", async () => {
    let callback: FrameRequestCallback | undefined;
    vi.stubGlobal(
      "requestAnimationFrame",
      vi.fn((cb: FrameRequestCallback) => {
        callback = cb;
        return 1;
      })
    );
    vi.stubGlobal(
      "cancelAnimationFrame",
      vi.fn(() => {
        callback = undefined;
      })
    );
    const { container, onRender, settingsWrites } = await mountApp();
    const handle = container.querySelector(".app-sider-resize-handle")!;
    const sider = container.querySelector(
      ".app-resizable-sider"
    ) as HTMLDivElement;
    fireEvent.mouseDown(handle, { clientX: 280 });
    for (let i = 1; i <= 100; i++)
      fireEvent.mouseMove(window, { clientX: 280 + i });
    act(() => callback?.(16));
    expect(sider.style.width).toBe("380px");
    expect(sider.style.flexBasis).toBe("380px");
    expect(onRender).not.toHaveBeenCalled();
    expect(settingsWrites()).toHaveLength(0);
    fireEvent.mouseUp(window, { clientX: 380 });
    expect(useSettingsStore.getState().sidebarWidth).toBe(380);
    expect(settingsWrites()).toHaveLength(1);
    // Profiler 也会记录其他独立提交；持久化计数才是完成拖动的契约。
    expect(onRender).toHaveBeenCalled();
  });
  it.each(["未移动", "失焦取消", "卸载取消"])(
    "%s不写持久化，后续 mouseup 无副作用",
    async (kind) => {
      vi.stubGlobal(
        "requestAnimationFrame",
        vi.fn(() => 1)
      );
      vi.stubGlobal("cancelAnimationFrame", vi.fn());
      const { container, unmount, settingsWrites } = await mountApp();
      const handle = container.querySelector(".app-sider-resize-handle")!;
      fireEvent.mouseDown(handle, { clientX: 280 });
      if (kind !== "未移动") fireEvent.mouseMove(window, { clientX: 340 });
      if (kind === "失焦取消") fireEvent.blur(window);
      if (kind === "卸载取消") unmount();
      fireEvent.mouseUp(window, { clientX: 340 });
      expect(useSettingsStore.getState().sidebarWidth).toBe(280);
      expect(settingsWrites()).toHaveLength(0);
    }
  );
});
