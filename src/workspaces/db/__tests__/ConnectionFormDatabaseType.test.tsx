import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ConnectionForm } from "../components/connection/ConnectionForm";
import { useConnectionStore } from "../stores/connectionStore";
import * as api from "../services/tauriCommands";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "../utils/toast";
import { renderToaster } from "./renderToaster";
import { selectOption } from "../../../test/selectOption";

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

vi.mock("../services/tauriCommands", () => ({
  listSavedConnections: vi.fn(),
  saveConnection: vi.fn(),
  deleteSavedConnection: vi.fn(),
  reorderConnections: vi.fn(),
  reorderConnectionGroups: vi.fn(),
  listConnectionGroups: vi.fn(),
  createConnectionGroup: vi.fn(),
  renameConnectionGroup: vi.fn(),
  deleteConnectionGroup: vi.fn(),
  setConnectionGroupCollapsed: vi.fn(),
  moveConnectionToGroup: vi.fn(),
  testConnection: vi.fn(),
  connect: vi.fn(),
  reconnect: vi.fn(),
  disconnect: vi.fn(),
  forceDisconnect: vi.fn(),
  pingConnection: vi.fn(),
  getSessionInfo: vi.fn(),
  getSessionInfoCached: vi.fn(),
  invalidateSessionInfoCache: vi.fn(),
}));

const mockApi = vi.mocked(api);
const mockOpen = vi.mocked(open);

const clear = { action: "clear" } as const;
/** 未填写任何凭据时提交的内容。 */
const noSecrets = { password: clear, ssl_pkcs12_password: clear };
const savedResult = { id: "saved", needs_reconnect: false };

async function selectFile(name: string) {
  // 等待文件对话框的 Promise 回调和 React 更新，包括取消选择的情况。
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
}

function fillRequiredFields() {
  for (const [name, value] of [
    ["连接名称", "新连接"],
    ["主机地址", "db.example.com"],
    ["用户名", "root"],
  ]) {
    fireEvent.change(screen.getByRole("textbox", { name }), {
      target: { value },
    });
  }
}

describe("ConnectionForm database type defaults", () => {
  beforeEach(() => {
    renderToaster();
    vi.clearAllMocks();
    mockOpen.mockReset();
    if (!window.matchMedia) {
      vi.stubGlobal("matchMedia", () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      }));
    }
    useConnectionStore.setState({
      savedConnections: [],
      connectionGroups: [],
      activeConnections: {},
      activeConnId: null,
      activeConnection: null,
      loading: false,
      error: null,
      showConnectionForm: true,
      editingConnection: null,
    });
  });

  it("新建连接默认选择 MySQL 并使用 3306 端口", () => {
    render(<ConnectionForm />);

    expect(screen.getByText("MySQL")).toBeInTheDocument();
    expect(screen.getByRole("spinbutton", { name: "端口" })).toHaveValue(3306);
  }, 20_000);

  it("新建服务端连接默认通过复选框隐藏 SSL 与 SSH 配置", () => {
    render(<ConnectionForm />);

    const sslToggle = screen.getByRole("checkbox", {
      name: "使用 SSL / TLS",
    });
    expect(sslToggle).not.toBeChecked();
    expect(sslToggle).not.toHaveAttribute("aria-controls");
    expect(
      screen.getByRole("checkbox", { name: "使用 SSH 隧道" })
    ).not.toBeChecked();
    expect(screen.queryByRole("tab", { name: "直接连接" })).toBeNull();
    expect(screen.queryByRole("tab", { name: "SSH 隧道" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "SSL 模式" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "SSH 服务器" })).toBeNull();
  });

  it("勾选使用 SSL 后显示 SSL 配置", () => {
    render(<ConnectionForm />);

    const sslToggle = screen.getByRole("checkbox", {
      name: "使用 SSL / TLS",
    });
    fireEvent.click(sslToggle);

    expect(sslToggle).toHaveAttribute("aria-controls", "ssl-configuration");
    expect(
      screen.getByRole("combobox", { name: "SSL 模式" })
    ).toBeInTheDocument();
    expect(
      screen.getByText("加密连接（系统信任库 + 校验主机名）")
    ).toBeInTheDocument();
  });

  it("选择 CA 证书后将系统文件路径回填到输入框", async () => {
    mockOpen.mockResolvedValue("/certs/company-ca.pem");
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    await selectFile("选择 CA 证书文件");

    await waitFor(() => {
      expect(
        screen.getByRole("textbox", { name: "CA 证书路径（PEM）" })
      ).toHaveValue("/certs/company-ca.pem");
    });
    expect(mockOpen).toHaveBeenCalledWith({
      title: "选择 CA 证书文件",
      multiple: false,
      directory: false,
      filters: [{ name: "PEM 证书", extensions: ["pem", "crt"] }],
    });
  });

  it("选择 PKCS#12 文件后将系统文件路径回填到输入框", async () => {
    mockOpen.mockResolvedValue("/certs/client.p12");
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    await selectFile("选择 PKCS#12 文件");

    await waitFor(() => {
      expect(
        screen.getByRole("textbox", {
          name: "客户端 PKCS#12 路径（可选）",
        })
      ).toHaveValue("/certs/client.p12");
    });
    expect(mockOpen).toHaveBeenCalledWith({
      title: "选择 PKCS#12 文件",
      multiple: false,
      directory: false,
      filters: [{ name: "PKCS#12", extensions: ["p12", "pfx"] }],
    });
  });

  it("勾选使用 SSH 隧道后显示 SSH 配置", () => {
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));

    expect(
      screen.getByRole("textbox", { name: "SSH 服务器" })
    ).toBeInTheDocument();
    expect(screen.getByRole("spinbutton", { name: "SSH 端口" })).toHaveValue(22);
  });

  it("选择 SSH 私钥后回填路径且不限制文件扩展名", async () => {
    mockOpen.mockResolvedValue("/Users/demo/.ssh/id_ed25519");
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    await selectFile("选择 SSH 私钥文件");

    await waitFor(() => {
      expect(screen.getByRole("textbox", { name: "SSH 私钥路径" })).toHaveValue(
        "/Users/demo/.ssh/id_ed25519"
      );
    });
    expect(mockOpen).toHaveBeenCalledWith({
      title: "选择 SSH 私钥文件",
      multiple: false,
      directory: false,
    });
  });

  it("取消系统文件选择时保留手动输入的路径", async () => {
    mockOpen.mockResolvedValue(null);
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    const keyPathInput = screen.getByRole("textbox", {
      name: "SSH 私钥路径",
    });
    fireEvent.change(keyPathInput, {
      target: { value: "/manually-entered/id_rsa" },
    });
    await selectFile("选择 SSH 私钥文件");

    expect(mockOpen).toHaveBeenCalledTimes(1);
    expect(keyPathInput).toHaveValue("/manually-entered/id_rsa");
  });

  it("系统文件选择失败时保留原路径并提示失败原因", async () => {
    mockOpen.mockRejectedValue(new Error("permission denied"));
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    const keyPathInput = screen.getByRole("textbox", {
      name: "SSH 私钥路径",
    });
    fireEvent.change(keyPathInput, {
      target: { value: "/manually-entered/id_rsa" },
    });
    await selectFile("选择 SSH 私钥文件");

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "选择 SSH 私钥文件失败：permission denied"
    );
    expect(keyPathInput).toHaveValue("/manually-entered/id_rsa");
  });

  it("编辑已有 SSL 与 SSH 配置时自动勾选并回填", () => {
    useConnectionStore.setState({
      editingConnection: {
        id: "secured",
        database_type: "postgres",
        name: "Secured PostgreSQL",
        host: "db.internal",
        port: 5432,
        username: "postgres",
        ssl_mode: "required",
        ssh: {
          host: "jump.internal",
          port: 22,
          username: "deploy",
          password: "none",
        },
      },
    });

    render(<ConnectionForm />);

    expect(
      screen.getByRole("checkbox", { name: "使用 SSL / TLS" })
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "使用 SSH 隧道" })
    ).toBeChecked();
    expect(
      screen.getByRole("combobox", { name: "SSL 模式" })
    ).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toHaveValue(
      "jump.internal"
    );
  });

  it("切换到无 SSH 的编辑连接时清空上一个 SSH 配置", async () => {
    useConnectionStore.setState({
      editingConnection: {
        id: "with-ssh",
        database_type: "postgres",
        name: "With SSH",
        host: "db.internal",
        port: 5432,
        username: "postgres",
        ssh: {
          host: "jump.internal",
          port: 2202,
          username: "deploy",
          password: "saved",
          private_key_path: "/tmp/id_rsa",
        },
      },
    });
    render(<ConnectionForm />);

    act(() => {
      useConnectionStore.setState({
        editingConnection: {
          id: "direct",
          database_type: "postgres",
          name: "Direct",
          host: "direct.internal",
          port: 5432,
          username: "postgres",
        },
      });
    });

    await waitFor(() => {
      expect(
        screen.getByRole("checkbox", { name: "使用 SSH 隧道" })
      ).not.toBeChecked();
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));

    expect(screen.getByRole("textbox", { name: "SSH 服务器" })).toHaveValue("");
    expect(screen.getByRole("spinbutton", { name: "SSH 端口" })).toHaveValue(22);
    expect(screen.getByRole("textbox", { name: "SSH 用户名" })).toHaveValue("");
    expect(screen.getByLabelText("SSH 密码")).toHaveValue("");
    expect(screen.getByRole("textbox", { name: "SSH 私钥路径" })).toHaveValue(
      ""
    );
  });

  it.each(["disabled", " DISABLED ", "off", " NONE "])(
    "编辑禁用 SSL 模式 %s 时保持未勾选",
    (sslMode) => {
      useConnectionStore.setState({
        editingConnection: {
          id: "ssl-disabled",
          database_type: "postgres",
          name: "SSL Disabled",
          host: "db.internal",
          port: 5432,
          username: "postgres",
          ssl_mode: sslMode,
        },
      });

      render(<ConnectionForm />);

      expect(
        screen.getByRole("checkbox", { name: "使用 SSL / TLS" })
      ).not.toBeChecked();
      expect(screen.queryByRole("combobox", { name: "SSL 模式" })).toBeNull();
    }
  );

  it("编辑带空格和大写的 SSL 模式时规范化并正确回填", () => {
    useConnectionStore.setState({
      editingConnection: {
        id: "ssl-required",
        database_type: "postgres",
        name: "SSL Required",
        host: "db.internal",
        port: 5432,
        username: "postgres",
        ssl_mode: " REQUIRED ",
      },
    });

    render(<ConnectionForm />);

    expect(
      screen.getByRole("checkbox", { name: "使用 SSL / TLS" })
    ).toBeChecked();
    expect(
      screen.getByText("加密连接（系统信任库 + 校验主机名）")
    ).toBeInTheDocument();
  });

  it("取消 SSL 与 SSH 选项后保存时移除原配置", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    useConnectionStore.setState({
      editingConnection: {
        id: "secured",
        database_type: "postgres",
        name: "Secured PostgreSQL",
        host: "db.internal",
        port: 5432,
        username: "postgres",
        ssl_mode: "required",
        ssh: {
          host: "jump.internal",
          port: 22,
          username: "deploy",
          password: "none",
        },
      },
    });
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        id: "secured",
        database_type: "postgres",
        name: "Secured PostgreSQL",
        host: "db.internal",
        port: 5432,
        username: "postgres",
        ...noSecrets,
        database: undefined,
      });
      expect(mockApi.saveConnection.mock.calls[0][0]).not.toHaveProperty(
        "group_id"
      );
    });
  });

  it("未展开高级设置就保存时，保留原有字符集、会话 SQL 与安全设置", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    const config = {
      id: "advanced",
      database_type: "mysql" as const,
      name: "生产只读",
      host: "db.internal",
      port: 3306,
      username: "readonly",
      client_charset: "latin1",
      session_init_commands: ["SET SESSION max_execution_time = 30000"],
      read_only: true,
      skip_dangerous_sql_confirm: true,
    };
    useConnectionStore.setState({ editingConnection: config });
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        ...config,
        ...noSecrets,
      });
    });
  });

  it("新建连接保存并连接时，按后端返回的 ID 连接", async () => {
    const config = {
      id: "generated",
      name: "新连接",
      host: "db.example.com",
      port: 3306,
      username: "root",
      password: "saved" as const,
    };
    mockApi.saveConnection.mockResolvedValue({
      id: "generated",
      needs_reconnect: false,
    });
    mockApi.listSavedConnections.mockResolvedValue([config]);
    mockApi.connect.mockResolvedValue({ connId: "conn-new", config });
    render(<ConnectionForm />);
    fillRequiredFields();
    fireEvent.change(screen.getByLabelText("密码"), {
      target: { value: "typed" },
    });

    fireEvent.click(screen.getByRole("button", { name: "保存并连接" }));

    await waitFor(() =>
      expect(useConnectionStore.getState().activeConnId).toBe("conn-new")
    );
    const submitted = mockApi.saveConnection.mock.calls[0][0];
    expect(submitted.id).toBeUndefined();
    expect(submitted.password).toEqual({ action: "set", value: "typed" });
    expect(mockApi.connect).toHaveBeenCalledExactlyOnceWith("generated");
    expect(useConnectionStore.getState().activeConnection?.config.id).toBe(
      "generated"
    );
  });

  it("保存失败时不继续连接", async () => {
    mockApi.saveConnection.mockRejectedValue("磁盘已满");
    render(<ConnectionForm />);
    fillRequiredFields();

    fireEvent.click(screen.getByRole("button", { name: "保存并连接" }));

    await waitFor(() =>
      expect(useConnectionStore.getState().error).toBe("磁盘已满")
    );
    expect(mockApi.connect).not.toHaveBeenCalled();
  });

  it.each([
    ["连接名称", "新名称", false],
    ["主机地址", "new-host", true],
  ])("只保存已连接配置的%s时，按需提示重新连接", async (field, value, hint) => {
    const config = {
      id: "a",
      database_type: "mysql" as const,
      name: "A",
      host: "a-host",
      port: 3306,
      username: "root",
    };
    const connection = { connId: "conn-a", config };
    mockApi.saveConnection.mockResolvedValue({
      id: "a",
      needs_reconnect: hint,
    });
    mockApi.listSavedConnections.mockResolvedValue([config]);
    useConnectionStore.setState({
      editingConnection: config,
      activeConnections: { "conn-a": connection },
      activeConnId: "conn-a",
      activeConnection: connection,
    });
    render(<ConnectionForm />);
    fireEvent.change(screen.getByRole("textbox", { name: field }), {
      target: { value },
    });

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "保存" }));
    });
    // 提示按发出顺序异步显示；后发的标记出现时，保存的提示若有也已显示。
    toast.info("标记");
    await screen.findByText("标记");

    expect(mockApi.saveConnection).toHaveBeenCalledTimes(1);
    expect(screen.queryAllByText(/重新连接后生效/)).toHaveLength(hint ? 1 : 0);
  });

  it("提交时标出全部无效字段，改正后立即消除对应提示", () => {
    render(<ConnectionForm />);
    expect(screen.queryByRole("alert")).toBeNull();

    fireEvent.change(screen.getByRole("spinbutton", { name: "端口" }), {
      target: { value: "70000" },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    expect(
      screen.getAllByRole("alert").map((item) => item.textContent)
    ).toEqual([
      "请输入连接名称",
      "请输入主机地址",
      "端口须为 1–65535 的整数",
      "请输入用户名",
      "请输入 SSH 服务器地址",
      "请输入 SSH 用户名",
    ]);
    expect(mockApi.saveConnection).not.toHaveBeenCalled();

    const nameInput = screen.getByRole("textbox", { name: "连接名称" });
    expect(nameInput).toBeInvalid();
    expect(nameInput).toHaveAccessibleDescription("请输入连接名称");
    fireEvent.change(nameInput, { target: { value: "开发库" } });
    expect(nameInput).toBeValid();
    expect(screen.queryByText("请输入连接名称")).toBeNull();
  });

  it("只有 SQL Server 未勾选 SSL 时，说明不校验服务器证书", async () => {
    const note = /SQL Server 只加密登录过程，且不校验服务器证书/;
    render(<ConnectionForm />);
    expect(screen.queryByText(note)).toBeNull();

    await selectOption("数据库类型", "SQL Server");
    expect(screen.getByText(note)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    expect(screen.queryByText(note)).toBeNull();
  });

  it("切换到不需要 CA 的 SSL 模式后，不再提示缺少 CA 证书", async () => {
    render(<ConnectionForm />);
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    await selectOption(
      "SSL 模式",
      "VERIFY_CA（自定义 CA PEM，不校验证书主机名）"
    );
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));
    expect(screen.getByText(/请填写 CA 证书路径/)).toBeInTheDocument();

    await selectOption("SSL 模式", "加密但不校验证书（仅调试用，不安全）");

    expect(screen.queryByText(/请填写 CA 证书路径/)).toBeNull();
    expect(screen.getByText(/当前模式不校验服务端证书/)).toBeInTheDocument();
  });

  it("输入弯引号时还原为直引号", () => {
    render(<ConnectionForm />);
    const input = screen.getByRole("textbox", { name: "连接名称" });
    fireEvent.change(input, { target: { value: "\u201C开发\u201D库" } });
    expect(input).toHaveValue('"开发"库');
  });

  it("编辑已分组的 PostgreSQL 连接并改名后，保存时保留分组", async () => {
    const config = {
      id: "postgres-1",
      database_type: "postgres" as const,
      name: "PostgreSQL",
      host: "db.internal",
      port: 5432,
      username: "postgres",
      group_id: "servers",
    };
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([
      { ...config, name: "Staging PostgreSQL" },
    ]);
    useConnectionStore.setState({ editingConnection: config });
    render(<ConnectionForm />);

    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "Staging PostgreSQL" },
    });
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith(
        expect.objectContaining({
          id: "postgres-1",
          database_type: "postgres",
          name: "Staging PostgreSQL",
          group_id: "servers",
        })
      );
    });
  });

  it("开启 SSL 并填写证书配置后保存时提交完整 SSL 字段", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    render(<ConnectionForm />);

    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "TLS MySQL" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
      target: { value: "db.example.com" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "用户名" }), {
      target: { value: "root" },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));

    await selectOption("SSL 模式", "VERIFY_IDENTITY（自定义 CA + 校验主机名）");
    fireEvent.change(
      screen.getByRole("textbox", { name: "CA 证书路径（PEM）" }),
      { target: { value: " /certs/ca.pem " } }
    );
    fireEvent.change(
      screen.getByRole("textbox", { name: "客户端 PKCS#12 路径（可选）" }),
      { target: { value: " /certs/client.p12 " } }
    );
    fireEvent.change(screen.getByLabelText("PKCS#12 密码（可选）"), {
      target: { value: "secret" },
    });
    fireEvent.change(
      screen.getByRole("textbox", { name: "TLS 校验主机名（可选）" }),
      { target: { value: " db.internal " } }
    );
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        database_type: "mysql",
        name: "TLS MySQL",
        host: "db.example.com",
        port: 3306,
        username: "root",
        ...noSecrets,
        database: undefined,
        ssl_mode: "verify_identity",
        ssl_ca_path: "/certs/ca.pem",
        ssl_pkcs12_path: "/certs/client.p12",
        ssl_pkcs12_password: { action: "set", value: "secret" },
        ssl_tls_hostname: "db.internal",
      });
    });
  });

  it("VERIFY_CA 模式缺少 CA 路径时阻止保存", async () => {
    render(<ConnectionForm />);

    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "Invalid TLS" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
      target: { value: "db.example.com" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "用户名" }), {
      target: { value: "root" },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSL / TLS" }));
    await selectOption("SSL 模式", "VERIFY_CA（自定义 CA PEM，不校验证书主机名）");
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    expect(
      await screen.findByText(
        "VERIFY_CA / VERIFY_IDENTITY 模式下请填写 CA 证书路径"
      )
    ).toBeInTheDocument();
    expect(mockApi.saveConnection).not.toHaveBeenCalled();
  });

  it("开启 SSH 并填写隧道配置后保存时提交嵌套 SSH 对象", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    render(<ConnectionForm />);

    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "SSH MySQL" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
      target: { value: "db.internal" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "用户名" }), {
      target: { value: "root" },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: "使用 SSH 隧道" }));
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 服务器" }), {
      target: { value: "jump.example.com" },
    });
    fireEvent.change(screen.getByRole("spinbutton", { name: "SSH 端口" }), {
      target: { value: "2202" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 用户名" }), {
      target: { value: "deploy" },
    });
    fireEvent.change(screen.getByLabelText("SSH 密码"), {
      target: { value: "ssh-secret" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "SSH 私钥路径" }), {
      target: { value: "/keys/id_ed25519" },
    });
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        database_type: "mysql",
        name: "SSH MySQL",
        host: "db.internal",
        port: 3306,
        username: "root",
        ...noSecrets,
        database: undefined,
        ssh: {
          host: "jump.example.com",
          port: 2202,
          username: "deploy",
          password: { action: "set", value: "ssh-secret" },
          private_key_path: "/keys/id_ed25519",
        },
      });
    });
  });

  it("编辑缺少 database_type 的旧连接时按 MySQL 显示", () => {
    useConnectionStore.setState({
      editingConnection: {
        id: "legacy",
        name: "Legacy",
        host: "localhost",
        port: 3306,
        username: "root",
      },
    });

    render(<ConnectionForm />);

    expect(screen.getByText("MySQL")).toBeInTheDocument();
    expect(screen.getByRole("spinbutton", { name: "端口" })).toHaveValue(3306);
  });

  it("新建连接可选择 PostgreSQL 并自动切换到 5432 端口", async () => {
    render(<ConnectionForm />);

    await selectOption("数据库类型", "PostgreSQL");

    await waitFor(() => {
      expect(screen.getByRole("spinbutton", { name: "端口" })).toHaveValue(5432);
    });
  });

  it("新建连接可选择 SQL Server，自动切换到 1433 端口并保留服务端数据库字段", async () => {
    render(<ConnectionForm />);

    await selectOption("数据库类型", "SQL Server");

    await waitFor(() => {
      expect(screen.getByRole("spinbutton", { name: "端口" })).toHaveValue(1433);
    });
    expect(
      screen.getByRole("textbox", { name: "主机地址" })
    ).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "用户名" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "数据库" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "SQLite 文件" })).toBeNull();
    expect(
      screen.getByRole("checkbox", { name: "使用 SSL / TLS" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("checkbox", { name: "使用 SSH 隧道" })
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("高级：只读与安全"));
    expect(screen.getByLabelText("只读连接")).toBeInTheDocument();
    expect(screen.getByLabelText("高危 SQL")).toBeInTheDocument();
  });

  it("新建连接可选择 ClickHouse，自动切换到 8123 端口并保留服务端连接字段", async () => {
    render(<ConnectionForm />);

    await selectOption("数据库类型", "ClickHouse");

    await waitFor(() => {
      expect(screen.getByRole("spinbutton", { name: "端口" })).toHaveValue(8123);
    });
    expect(
      screen.getByRole("textbox", { name: "主机地址" })
    ).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "用户名" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "数据库" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "SQLite 文件" })).toBeNull();
    expect(
      screen.getByRole("checkbox", { name: "使用 SSL / TLS" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("checkbox", { name: "使用 SSH 隧道" })
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("高级：只读与安全"));
    expect(screen.getByLabelText("只读连接")).toBeInTheDocument();
    expect(screen.getByLabelText("高危 SQL")).toBeInTheDocument();
  });

  it("保存 SQL Server 连接时提交 sqlserver 类型和常规服务端配置", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    render(<ConnectionForm />);

    await selectOption("数据库类型", "SQL Server");
    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "SQL Server Dev" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
      target: { value: "sql.example.com" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "用户名" }), {
      target: { value: "sa" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "数据库" }), {
      target: { value: "appdb" },
    });
    fireEvent.click(screen.getByText("高级：只读与安全"));
    fireEvent.click(screen.getByLabelText("只读连接"));
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        database_type: "sqlserver",
        name: "SQL Server Dev",
        host: "sql.example.com",
        port: 1433,
        username: "sa",
        ...noSecrets,
        database: "appdb",
        read_only: true,
      });
    });
  });

  it("保存 ClickHouse 连接时提交 clickhouse 类型和常规服务端配置", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    render(<ConnectionForm />);

    await selectOption("数据库类型", "ClickHouse");
    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "ClickHouse Dev" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
      target: { value: "clickhouse.example.com" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "用户名" }), {
      target: { value: "default" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "数据库" }), {
      target: { value: "analytics" },
    });
    fireEvent.click(screen.getByText("高级：只读与安全"));
    fireEvent.click(screen.getByLabelText("只读连接"));
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        database_type: "clickhouse",
        name: "ClickHouse Dev",
        host: "clickhouse.example.com",
        port: 8123,
        username: "default",
        ...noSecrets,
        database: "analytics",
        read_only: true,
      });
    });
  });

  it("新建连接可选择 SQLite 并仅显示文件路径和安全设置", async () => {
    render(<ConnectionForm />);

    await selectOption("数据库类型", "SQLite");

    expect(
      await screen.findByRole("textbox", { name: "SQLite 文件" })
    ).toBeInTheDocument();
    expect(screen.queryByRole("spinbutton", { name: "端口" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "主机地址" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "用户名" })).toBeNull();
    expect(screen.getByLabelText("只读连接")).toBeInTheDocument();
    expect(screen.getByLabelText("高危 SQL")).toBeInTheDocument();
    expect(screen.queryByText(/SSL \/ TLS/)).toBeNull();
    expect(
      screen.queryByRole("checkbox", { name: "使用 SSL / TLS" })
    ).toBeNull();
    expect(
      screen.queryByRole("checkbox", { name: "使用 SSH 隧道" })
    ).toBeNull();
  });

  it("保存 SQLite 连接时提交本地文件配置", async () => {
    mockApi.saveConnection.mockResolvedValue(savedResult);
    mockApi.listSavedConnections.mockResolvedValue([]);
    render(<ConnectionForm />);

    await selectOption("数据库类型", "SQLite");
    fireEvent.change(screen.getByRole("textbox", { name: "连接名称" }), {
      target: { value: "Local SQLite" },
    });
    fireEvent.change(
      await screen.findByRole("textbox", { name: "SQLite 文件" }),
      {
        target: { value: " /tmp/app.db " },
      }
    );
    fireEvent.click(screen.getByLabelText("只读连接"));
    fireEvent.click(screen.getByRole("button", { name: /保存$/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith({
        database_type: "sqlite",
        name: "Local SQLite",
        host: "",
        port: 0,
        username: "",
        ...noSecrets,
        database: undefined,
        sqlite_path: "/tmp/app.db",
        read_only: true,
        skip_dangerous_sql_confirm: false,
      });
      expect(mockApi.saveConnection.mock.calls[0][0]).not.toHaveProperty(
        "group_id"
      );
    });
  });

  it("编辑已分组的 SQLite 文件路径后，保存并连接时保留分组", async () => {
    const config = {
      id: "sqlite-1",
      database_type: "sqlite" as const,
      name: "Local SQLite",
      host: "",
      port: 0,
      username: "",
      sqlite_path: "/tmp/app.db",
      group_id: "local-files",
    };
    const updatedConfig = { ...config, sqlite_path: "/tmp/staging.db" };
    mockApi.saveConnection.mockResolvedValue({
      id: "sqlite-1",
      needs_reconnect: false,
    });
    mockApi.listSavedConnections.mockResolvedValue([updatedConfig]);
    mockApi.connect.mockResolvedValue({
      connId: "sqlite-session",
      config: updatedConfig,
    });
    useConnectionStore.setState({ editingConnection: config });
    render(<ConnectionForm />);

    fireEvent.change(screen.getByRole("textbox", { name: "SQLite 文件" }), {
      target: { value: " /tmp/staging.db " },
    });
    fireEvent.click(screen.getByRole("button", { name: /保存并连接/ }));

    await waitFor(() => {
      expect(mockApi.saveConnection).toHaveBeenCalledWith(
        expect.objectContaining(updatedConfig)
      );
      expect(mockApi.connect).toHaveBeenCalledWith("sqlite-1");
    });
  });

  it("连接表单操作按钮固定在独立底部区域，不放入滚动内容", () => {
    const { container } = render(<ConnectionForm />);

    const scrollArea = container.querySelector(".connection-form-scroll");
    const actions = container.querySelector(".connection-form-actions");
    const saveAndConnectButton = screen.getByRole("button", {
      name: /保存并连接/,
    });

    expect(scrollArea).toBeInTheDocument();
    expect(actions).toBeInTheDocument();
    expect(actions).toContainElement(saveAndConnectButton);
    expect(scrollArea).not.toContainElement(saveAndConnectButton);
  });

  it("测试失败时完整保留多行详情并限制长输出的显示区域", async () => {
    const errorDetails =
      "SSH 主机密钥与缓存不一致\nHost key verification failed.\n" +
      "SHA256:" +
      "a".repeat(200);
    mockApi.testConnection.mockRejectedValueOnce(errorDetails);
    useConnectionStore.setState({
      editingConnection: {
        id: "ssh-error",
        name: "SSH 错误详情",
        host: "db.internal",
        port: 3306,
        username: "root",
      },
    });
    render(<ConnectionForm />);

    fireEvent.click(screen.getByRole("button", { name: /测试连接/ }));

    const details = await screen.findByText(errorDetails, {
      normalizer: (value) => value,
    });
    expect(details).toHaveStyle({
      whiteSpace: "pre-wrap",
      overflowWrap: "anywhere",
      overflowY: "auto",
    });
    expect(details.style.maxHeight).not.toBe("");
    expect(details.style.maxHeight).not.toBe("none");
    expect(screen.getByRole("button", { name: /保存并连接/ })).toBeVisible();
  });
});
