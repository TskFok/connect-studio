/**
 * @vitest-environment jsdom
 */
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CONSOLE_STATUS_PATH, CONSOLE_WORKSPACE_PATH } from "../../lib/console-error-logs-panel";
import { ConnectionsPage } from "../connections-page";
import type { ConnectionProfile, SshProfile } from "../../types/connections";

const {
  navigateMock,
  setCurrentConnectionMock,
  upsertSshProfileMock,
  deleteConnectionMock,
  testSshProfileMock,
  upsertConnectionMock,
  recordErrorLogMock,
  probeMock,
  sshProfiles,
  binding,
} = vi.hoisted(() => ({
  navigateMock: vi.fn(),
  setCurrentConnectionMock: vi.fn(),
  upsertSshProfileMock: vi.fn(),
  deleteConnectionMock: vi.fn(),
  testSshProfileMock: vi.fn(),
  upsertConnectionMock: vi.fn(),
  recordErrorLogMock: vi.fn(),
  probeMock: vi.fn(),
  sshProfiles: [] as SshProfile[],
  binding: { sshProfileId: null as string | null },
}));

const connection = {
  id: "conn-1",
  name: "开发集群",
  baseUrl: "https://es.example.com:9200",
  username: "elastic",
  auth: { type: "basic" },
  tls: { mode: "default" },
  environment: "dev",
  readonly: false,
  insecureTls: false,
  sshProfileId: null,
  createdAt: "2026-09-01T00:00:00.000Z",
  updatedAt: "2026-09-01T00:00:00.000Z",
  lastUsedAt: "2026-09-01T00:00:00.000Z",
  secret: "saved",
} satisfies ConnectionProfile;

const savedSshProfile = {
  id: "ssh-1",
  name: "跳板机",
  tunnel: {
    host: "bastion.example.com",
    port: 22,
    username: "ubuntu",
    authMethod: "password" as const,
    privateKeyPath: "",
  },
  createdAt: "2026-09-01T00:00:00.000Z",
  updatedAt: "2026-09-01T00:00:00.000Z",
  lastVerifiedAt: "2026-09-01T00:00:00.000Z",
  hostKeyPolicy: "trustOnFirstUse" as const,
  trustedHostKeySha256: null,
} satisfies SshProfile;

vi.mock("react-router-dom", () => ({
  Navigate: ({ to }: { to: string }) => <div data-testid="navigate">{to}</div>,
  useLocation: () => ({ pathname: "/connections", search: "", hash: "", state: null, key: "default" }),
  useNavigate: () => navigateMock,
}));

vi.mock("../../lib/tauri", () => ({
  testEsSshProfile: testSshProfileMock,
  validateTerminalSshTunnel: vi.fn(),
  trustTerminalSshHostKey: vi.fn(),
  probeEsConnection: probeMock,
}));

vi.mock("../../providers/app-state", () => ({
  useAppState: () => ({
    connections: [{ ...connection, ...binding }],
    sshProfiles: [...sshProfiles],
    currentConnection: connection,
    upsertConnection: upsertConnectionMock,
    upsertSshProfile: upsertSshProfileMock,
    deleteConnection: deleteConnectionMock,
    deleteSshProfile: vi.fn(),
    setCurrentConnection: setCurrentConnectionMock,
    getSshProfileForConnection: vi.fn(() => null),
    recordErrorLog: recordErrorLogMock,
  }),
}));

function renderConnectionsPage() {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <ConnectionsPage />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  window.localStorage.clear();
  navigateMock.mockClear();
  setCurrentConnectionMock.mockClear();
  sshProfiles.splice(0, sshProfiles.length);
  binding.sshProfileId = null;
  upsertConnectionMock.mockReset();
  recordErrorLogMock.mockReset();
  probeMock.mockReset();
  upsertSshProfileMock.mockReset();
  deleteConnectionMock.mockReset();
  testSshProfileMock.mockReset();
  deleteConnectionMock.mockResolvedValue(undefined);
  upsertSshProfileMock.mockImplementation(async () => {
    sshProfiles.push(savedSshProfile);
    return savedSshProfile;
  });
  testSshProfileMock.mockResolvedValue({
    ok: true,
    hostKeySha256: "SHA256:test-host-key",
  });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      matches: query.includes("1024px"),
      media: query,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
});

describe("ConnectionsPage", () => {
  it("默认在主画布展示统一连接管理列表，且没有独立 SSH 通道卡片标题", () => {
    renderConnectionsPage();

    expect(screen.getByRole("heading", { name: "Elasticsearch 连接管理" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "开发集群，打开 Console" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "已保存 SSH 通道" })).not.toBeInTheDocument();
  });

  it("连接管理页默认展示左侧工作区侧边栏，可收起并在顶栏恢复导航", () => {
    const { container } = renderConnectionsPage();

    const sidebar = screen.getByRole("complementary", { name: "Elasticsearch 侧边栏" });
    const navigation = within(sidebar).getByRole("navigation", { name: "工作区导航" });
    expect(container.querySelector(".es-sheet-header")).toBeNull();
    expect(within(navigation).getByRole("button", { name: "连接管理" })).toHaveAttribute("aria-pressed", "true");
    expect(within(navigation).getAllByRole("button").map((button) => button.textContent?.replace(/\d+$/, "")))
      .toEqual(["连接管理", "控制台", "索引治理", "集群状态", "错误日志"]);

    fireEvent.click(within(sidebar).getByRole("button", { name: "收起侧栏" }));
    expect(screen.queryByRole("complementary", { name: "Elasticsearch 侧边栏" })).toBeNull();
    const headerNav = screen.getByRole("navigation", { name: "工作区导航" });
    expect(headerNav.closest(".es-sheet-header")?.closest(".cs-sheet")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "展开侧栏" }));
    expect(screen.getByRole("complementary", { name: "Elasticsearch 侧边栏" })).toBeInTheDocument();
  });

  it("点击连接卡片或侧栏快捷项会选中并进入 Console", () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "开发集群，打开 Console" }));
    expect(setCurrentConnectionMock).toHaveBeenCalledWith("conn-1");
    expect(navigateMock).toHaveBeenCalledWith(CONSOLE_WORKSPACE_PATH);

    setCurrentConnectionMock.mockClear();
    navigateMock.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "快速进入 开发集群" }));
    expect(setCurrentConnectionMock).toHaveBeenCalledWith("conn-1");
    expect(navigateMock).toHaveBeenCalledWith(CONSOLE_WORKSPACE_PATH);
  });

  it("点击编辑后在右侧表单出现连接名称输入，而不是 Dialog 的 h3 标题", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));

    await waitFor(() => {
      expect(screen.getByPlaceholderText("例如 生产 ES / 预发日志集群")).toBeInTheDocument();
    });
    expect(screen.queryByRole("heading", { level: 3, name: "编辑连接" })).not.toBeInTheDocument();
  });

  it("绑定的 SSH 主机读取不到时拒绝保存，不绕过隧道直连", async () => {
    binding.sshProfileId = "term-1";
    probeMock.mockRejectedValue("此连接关联的 SSH 主机不可用，请在连接页检查配置。");
    renderConnectionsPage();
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const save = await screen.findByRole("button", { name: "验证并保存连接" });
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);

    await waitFor(() => expect(recordErrorLogMock).toHaveBeenCalledWith(
      expect.objectContaining({ summary: "此连接关联的 SSH 主机不可用，请在连接页检查配置。" }),
    ));
    expect(probeMock).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "conn-1", sshProfileId: "term-1" }), "root");
    expect(upsertConnectionMock).not.toHaveBeenCalled();
  });

  it.each([
    ["不改密码时保留", () => {}, { action: "keep" }],
    ["输入新密码时替换", () => fireEvent.change(screen.getByLabelText("Elasticsearch 密码"), { target: { value: "new-secret" } }), { action: "set", value: "new-secret" }],
    ["勾选清空时清空", () => fireEvent.click(screen.getByLabelText("清空已保存的 Elasticsearch 密码")), { action: "clear" }],
  ] as const)("编辑连接%s，测试与保存使用同一意图", async (_name, change, secret) => {
    probeMock.mockResolvedValue({ ok: true, status: 200, statusText: "OK", bodyText: '{"cluster_name":"dev","version":{"number":"8.0.0"},"tagline":"You Know, for Search"}' });
    upsertConnectionMock.mockResolvedValue(connection);
    renderConnectionsPage();
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    expect(await screen.findByLabelText("Elasticsearch 密码")).toHaveValue("");
    change();
    fireEvent.click(screen.getByRole("button", { name: "验证并保存连接" }));

    await waitFor(() => expect(upsertConnectionMock).toHaveBeenCalledWith(expect.objectContaining({ id: "conn-1", secret })));
    expect(probeMock).toHaveBeenCalledWith(expect.objectContaining({ id: "conn-1", secret }), "root");
  });

  it("点击新建连接出现空白表单", () => {
    renderConnectionsPage();

    fireEvent.click(screen.getAllByRole("button", { name: "新建连接" })[0]);

    expect(screen.getByPlaceholderText("例如 生产 ES / 预发日志集群")).toBeInTheDocument();
    expect(screen.getByPlaceholderText("例如 生产 ES / 预发日志集群")).toHaveValue("");
  });

  it("脏表单点取消会确认放弃，且取消不会触发进入 Console", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const nameInput = await screen.findByPlaceholderText("例如 生产 ES / 预发日志集群");
    fireEvent.change(nameInput, { target: { value: "改名后的集群" } });
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    expect(screen.getByRole("heading", { name: "放弃未保存的更改？" })).toBeInTheDocument();
    expect(navigateMock).not.toHaveBeenCalled();
  });

  it("从顶栏切换页面时先确认是否放弃连接表单的更改", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const nameInput = await screen.findByPlaceholderText("例如 生产 ES / 预发日志集群");
    fireEvent.change(nameInput, { target: { value: "改名后的集群" } });
    fireEvent.click(screen.getByRole("button", { name: "集群状态" }));

    const dialog = screen.getByRole("dialog", { name: "放弃未保存的更改？" });
    expect(navigateMock).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "放弃更改" }));
    expect(navigateMock).toHaveBeenCalledWith(CONSOLE_STATUS_PATH);
  });

  it("右侧表单脏时单击左侧连接仍进入 Console，不出现放弃确认", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const nameInput = await screen.findByPlaceholderText("例如 生产 ES / 预发日志集群");
    fireEvent.change(nameInput, { target: { value: "改名后的集群" } });
    fireEvent.click(screen.getByRole("button", { name: /开发集群/ }));

    expect(setCurrentConnectionMock).toHaveBeenCalledWith("conn-1");
    expect(navigateMock).toHaveBeenCalledWith(CONSOLE_WORKSPACE_PATH);
    expect(screen.queryByRole("heading", { name: "放弃未保存的更改？" })).not.toBeInTheDocument();
  });

  it("编辑中新建 SSH 通道保存成功后选中该通道", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    await screen.findByPlaceholderText("例如 生产 ES / 预发日志集群");
    fireEvent.click(screen.getByRole("button", { name: "新建 SSH 通道" }));

    expect(screen.getByRole("heading", { name: "新增 SSH 通道" })).toBeInTheDocument();

    fireEvent.change(screen.getByPlaceholderText("例如 生产跳板机 / 测试堡垒机"), {
      target: { value: "跳板机" },
    });
    fireEvent.change(screen.getByPlaceholderText("bastion.example.com"), {
      target: { value: "bastion.example.com" },
    });
    fireEvent.change(screen.getByPlaceholderText("ubuntu / root / deploy"), {
      target: { value: "ubuntu" },
    });
    fireEvent.change(screen.getByPlaceholderText("请输入 SSH 密码"), {
      target: { value: "secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "验证并保存 SSH 通道" }));

    await waitFor(() => {
      expect(screen.queryByRole("heading", { name: "新增 SSH 通道" })).not.toBeInTheDocument();
    });
    expect(upsertSshProfileMock).toHaveBeenCalled();
    expect(screen.getByText("跳板机")).toBeInTheDocument();
    expect(screen.getByText("已选中")).toBeInTheDocument();
  });

  it("删除正在编辑的连接后回到统一连接管理列表", async () => {
    renderConnectionsPage();

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    await screen.findByPlaceholderText("例如 生产 ES / 预发日志集群");
    fireEvent.click(screen.getByRole("button", { name: "删除" }));

    const confirmDialog = screen.getByRole("dialog", { name: "确认删除" });
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "删除" }));

    await waitFor(() => {
      expect(deleteConnectionMock).toHaveBeenCalledWith("conn-1");
    });
    expect(await screen.findByRole("heading", { name: "Elasticsearch 连接管理" })).toBeInTheDocument();
  });
});
