import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { TableStructure } from "../components/table/TableStructure";
import { useDatabaseStore } from "../stores/databaseStore";
import { useConnectionStore } from "../stores/connectionStore";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

function getPreviewDialog() {
  return screen.findByRole("dialog", { name: "SQL 预览" });
}

function renderStructure() {
  return render(<TableStructure />);
}

describe("表结构 SQL 预览", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue([]);
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      })),
    });
    const connection = {
      connId: "conn-mysql",
      config: {
        id: "conn-mysql",
        name: "测试",
        host: "localhost",
        port: 3306,
        username: "u",
        database_type: "mysql" as const,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-mysql": connection },
      activeConnId: "conn-mysql",
      activeConnection: connection,
    });
    useDatabaseStore.getState().reset();
    useDatabaseStore.setState({
      activeConnId: "conn-mysql",
      selectedDatabase: "myapp",
      selectedTable: "users",
      tableStructure: [
        {
          name: "id",
          column_type: "int",
          nullable: false,
          key: "PRI",
          default_value: null,
          extra: "",
          comment: "",
        },
      ],
      selectedTableInfo: {
        name: "users",
        table_type: "TABLE",
        engine: "InnoDB",
        rows: 0,
        data_length: 0,
        index_length: 0,
        comment: "",
      },
    });
  });

  it("新增列预览显示后端 SQL，只有保存才执行 DDL，且两次请求定义相同", async () => {
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "preview_add_column"
        ? ["ALTER TABLE `myapp`.`users` ADD COLUMN `nickname` varchar(80) NULL"]
        : []
    );
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: /新增列/ }));
    fireEvent.change(screen.getByLabelText("列名"), {
      target: { value: "nickname" },
    });
    fireEvent.change(screen.getByLabelText("长度"), {
      target: { value: "80" },
    });
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    const preview = await getPreviewDialog();
    expect(
      await within(preview).findByText(
        /ADD COLUMN `nickname` varchar\(80\) NULL/
      )
    ).toBeVisible();
    const previewCall = vi
      .mocked(invoke)
      .mock.calls.find(([cmd]) => cmd === "preview_add_column");
    expect(previewCall?.[1]).toMatchObject({
      connId: "conn-mysql",
      database: "myapp",
      table: "users",
      request: {
        name: "nickname",
        column_type: "varchar(80)",
        nullable: true,
        default_value: null,
      },
    });
    expect(
      vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "add_column")
    ).toBe(false);
    fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
    fireEvent.click(screen.getByRole("button", { name: /保\s*存/ }));
    await waitFor(() =>
      expect(
        vi.mocked(invoke).mock.calls.find(([cmd]) => cmd === "add_column")?.[1]
      ).toEqual(previewCall?.[1])
    );
  });

  it("编辑列预览包含重命名、主键及表单最新值", async () => {
    vi.mocked(invoke).mockResolvedValue([
      "ALTER TABLE `myapp`.`users` CHANGE COLUMN `id` `user_id` int NOT NULL",
    ]);
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "编辑列 id" }));
    fireEvent.change(screen.getByLabelText("列名"), {
      target: { value: "user_id" },
    });
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    await getPreviewDialog();
    expect(
      await screen.findByText(/CHANGE COLUMN `id` `user_id`/)
    ).toBeVisible();
    expect(invoke).toHaveBeenCalledWith(
      "preview_alter_column",
      expect.objectContaining({
        request: expect.objectContaining({
          old_name: "id",
          new_name: "user_id",
          is_primary: true,
        }),
      }), undefined
    );
    expect(
      vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "alter_column")
    ).toBe(false);
  });

  it("表属性预览携带新表名与引擎且无变化时有明确提示", async () => {
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: /编辑表属性/ }));
    fireEvent.change(screen.getByLabelText("表名"), {
      target: { value: "members" },
    });
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    await getPreviewDialog();
    expect(await screen.findByText("没有需要执行的 SQL")).toBeVisible();
    expect(invoke).toHaveBeenCalledWith("preview_table_properties", {
      connId: "conn-mysql",
      database: "myapp",
      table: "users",
      newName: "members",
      engine: null,
    }, undefined);
  });

  it("空列名先显示表单校验，不发送预览请求", async () => {
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: /新增列/ }));
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    await waitFor(() => expect(screen.getByText("列名不能为空")).toBeVisible());
    expect(invoke).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("dialog", { name: "SQL 预览" })
    ).not.toBeInTheDocument();
  });

  it("预览失败显示错误并保留可继续编辑的表单", async () => {
    vi.mocked(invoke).mockRejectedValue("连接已断开");
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "编辑列 id" }));
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    const preview = await getPreviewDialog();
    expect(await within(preview).findByText("连接已断开")).toBeVisible();
    fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
    expect(screen.getByLabelText("列名")).toHaveValue("id");
  });

  it("保留表单里不显示的类型参数，避免只改注释却丢掉长度或精度", async () => {
    const connection = useConnectionStore.getState().activeConnection!;
    useConnectionStore.setState({
      activeConnection: {
        ...connection,
        config: { ...connection.config, database_type: "postgres" },
      },
    });
    useDatabaseStore.setState({
      tableStructure: [
        {
          name: "code",
          column_type: "character varying(32)",
          nullable: false,
          key: "",
          default_value: null,
          extra: "",
          comment: "",
        },
      ],
    });
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "编辑列 code" }));
    expect(screen.queryByLabelText("长度")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("注释"), {
      target: { value: "编码" },
    });
    fireEvent.click(screen.getByRole("button", { name: "SQL 预览" }));
    await getPreviewDialog();
    expect(invoke).toHaveBeenCalledWith(
      "preview_alter_column",
      expect.objectContaining({
        request: expect.objectContaining({
          column_type: "character varying(32)",
          comment: "编码",
        }),
      }),
      undefined
    );
  });

  it.each(["enum('Active','Off')", "set('A','b','It''s (X), Y unsigned')"])(
    "只改注释时，预览与保存都原样提交 %s",
    async (columnType) => {
      useDatabaseStore.setState({
        tableStructure: [
          {
            name: "status",
            column_type: columnType,
            nullable: false,
            key: "",
            default_value: null,
            extra: "",
            comment: "",
          },
        ],
      });
      renderStructure();
      fireEvent.click(screen.getByRole("button", { name: "编辑列 status" }));
      fireEvent.change(screen.getByLabelText("注释"), {
        target: { value: "状态" },
      });
      const expectedArgs = expect.objectContaining({
        request: expect.objectContaining({
          column_type: columnType,
          comment: "状态",
        }),
      });
      fireEvent.click(screen.getByRole("button", { name: "SQL 预览" }));
      const preview = await getPreviewDialog();
      expect(invoke).toHaveBeenCalledWith(
        "preview_alter_column",
        expectedArgs,
        undefined
      );
      fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
      fireEvent.click(screen.getByRole("button", { name: "保存" }));
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith(
          "alter_column",
          expectedArgs,
          undefined
        )
      );
    }
  );

  it("切换到另一张表时关闭编辑弹窗和预览", async () => {
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "编辑列 id" }));
    fireEvent.click(screen.getByRole("button", { name: "SQL 预览" }));
    await getPreviewDialog();
    act(() => useDatabaseStore.setState({ selectedTable: "orders" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("删除列须二次确认，确认后才执行", async () => {
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "删除列 id" }));
    const dialog = screen.getByRole("dialog", { name: '确定删除列 "id" 吗?' });
    expect(invoke).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "drop_column",
        expect.objectContaining({ table: "users", columnName: "id" }),
        undefined
      )
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("关闭加载中的预览后，迟到的结果不会重新打开预览", async () => {
    let resolvePreview!: (sql: string[]) => void;
    vi.mocked(invoke).mockReturnValue(
      new Promise((resolve) => {
        resolvePreview = resolve;
      })
    );
    renderStructure();
    fireEvent.click(screen.getByRole("button", { name: "编辑列 id" }));
    fireEvent.click(screen.getByRole("button", { name: /SQL 预览/ }));
    const preview = await getPreviewDialog();
    fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
    await act(async () => {
      resolvePreview(["ALTER TABLE late_result"]);
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "SQL 预览" })
      ).not.toBeInTheDocument()
    );
  });
});
