import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ConnectionForm } from "../components/connection/ConnectionForm";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import type { ConnectionConfig, ConnectionInput } from "../types";
import { selectOption } from "../../../test/selectOption";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("../services/tauriCommands");

const mockApi = vi.mocked(api);

/** 三项凭据均已保存；前端只知道这一点，拿不到原文。 */
const saved: ConnectionConfig = {
  id: "a",
  database_type: "postgres",
  name: "A",
  host: "db.internal",
  port: 5432,
  username: "app",
  password: "saved",
  ssl_mode: "required",
  ssl_pkcs12_path: "/certs/client.p12",
  ssl_pkcs12_password: "saved",
  ssh: { host: "jump", port: 22, username: "ops", password: "saved" },
};

const secretsOf = (config: ConnectionInput) => ({
  数据库: config.password,
  SSH: config.ssh?.password,
  "PKCS#12": config.ssl_pkcs12_password,
});
const keep = { action: "keep" };
const clear = { action: "clear" };
const allKept = { 数据库: keep, SSH: keep, "PKCS#12": keep };

const fields = [
  ["数据库", "密码"],
  ["SSH", "SSH 密码"],
  ["PKCS#12", "PKCS#12 密码（可选）"],
] as const;

const clearOption = (credential: string) =>
  screen.getByRole("checkbox", {
    name: `清空已保存的${credential === "数据库" ? "数据库" : ` ${credential} `}密码`,
  });

async function submit(button: "测试连接" | "保存") {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: button }));
  });
  const { calls } =
    button === "保存"
      ? mockApi.saveConnection.mock
      : mockApi.testConnection.mock;
  return secretsOf(calls.at(-1)![0]);
}

function edit(config: ConnectionConfig | null) {
  useConnectionStore.setState({ editingConnection: config });
  render(<ConnectionForm />);
}

describe("连接表单的已保存密码", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useConnectionStore.setState(useConnectionStore.getInitialState(), true);
    useConnectionStore.setState({ showConnectionForm: true });
    mockApi.saveConnection.mockResolvedValue({
      id: "a",
      needs_reconnect: false,
    });
    mockApi.listSavedConnections.mockResolvedValue([saved]);
    mockApi.testConnection.mockResolvedValue({
      success: true,
      message: "连接成功",
      latency_ms: 1,
    });
    mockApi.listTerminalSshHosts.mockResolvedValue([]);
  });

  it.each(["测试连接", "保存"] as const)(
    "未修改密码时，%s沿用三项已保存的密码",
    async (button) => {
      edit(saved);
      for (const [, label] of fields) {
        expect(screen.getByLabelText(label)).toHaveValue("");
        expect(screen.getByLabelText(label)).toHaveAccessibleDescription(
          /已保存，不显示原文。留空保持不变/,
        );
      }
      fireEvent.change(screen.getByRole("textbox", { name: "主机地址" }), {
        target: { value: "new.internal" },
      });

      expect(await submit(button)).toEqual(allKept);
    },
  );

  it.each(fields)("可以只替换%s密码", async (credential, label) => {
    edit(saved);
    fireEvent.change(screen.getByLabelText(label), {
      target: { value: "new" },
    });

    expect(await submit("保存")).toEqual({
      ...allKept,
      [credential]: { action: "set", value: "new" },
    });
  });

  it.each(fields)("可以只清空%s密码", async (credential, label) => {
    edit(saved);
    const input = screen.getByLabelText(label);
    fireEvent.change(input, { target: { value: "new" } });
    fireEvent.click(clearOption(credential));

    expect(input).toBeDisabled();
    expect(input).toHaveValue("");
    expect(await submit("测试连接")).toEqual({
      ...allKept,
      [credential]: clear,
    });

    fireEvent.click(clearOption(credential));
    expect(await submit("测试连接")).toEqual(allKept);
  });

  it("没有已保存的密码时，不提供清空选项，留空即不设密码", async () => {
    edit({
      ...saved,
      password: "none",
      ssl_pkcs12_password: "none",
      ssh: { ...saved.ssh!, password: "none" },
    });

    expect(screen.queryByRole("checkbox", { name: /清空已保存/ })).toBeNull();
    expect(await submit("保存")).toEqual({
      数据库: clear,
      SSH: clear,
      "PKCS#12": clear,
    });
  });

  it("改用终端主机时清空 SSH 密码，改回手动填写后可以撤销", async () => {
    mockApi.listTerminalSshHosts.mockResolvedValue([
      { id: "t", name: "跳板机", host: "10.0.0.8", port: 22, username: "ops" },
    ] as Awaited<ReturnType<typeof api.listTerminalSshHosts>>);
    edit(saved);
    const label = "复用终端工作台 SSH 主机（可选）";

    await selectOption(label, "跳板机 (ops@10.0.0.8:22)");
    expect(await submit("测试连接")).toEqual({ ...allKept, SSH: clear });

    await selectOption(label, "不复用，手动填写下方 SSH 连接信息");
    expect(clearOption("SSH")).toBeChecked();
    fireEvent.click(clearOption("SSH"));
    expect(await submit("测试连接")).toEqual(allKept);
  });

  it("改为 SQLite 时清空所有密码", async () => {
    edit(saved);
    await selectOption("数据库类型", "SQLite");
    fireEvent.change(screen.getByRole("textbox", { name: "SQLite 文件" }), {
      target: { value: "/tmp/app.db" },
    });

    expect(await submit("保存")).toEqual({
      数据库: clear,
      SSH: undefined,
      "PKCS#12": clear,
    });
  });
});
