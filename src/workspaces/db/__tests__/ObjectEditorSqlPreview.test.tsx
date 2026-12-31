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
import { IndexEditor } from "../components/index/IndexEditor";
import { TriggerEditor } from "../components/trigger/TriggerEditor";
import { useConnectionStore } from "../stores/connectionStore";
import type {
  ColumnInfo,
  DatabaseType,
  IndexInfo,
  TriggerInfo,
} from "../types";
import { selectOption } from "../../../test/selectOption";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../utils/monacoSetup", () => ({ setupMonacoEditor: vi.fn() }));
vi.mock("@monaco-editor/react", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      aria-label="触发器语句体"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));

const columns: ColumnInfo[] = [
  {
    name: "email",
    column_type: "varchar(255)",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];
const originalIndex: IndexInfo = {
  name: "idx_old",
  unique: false,
  index_type: "BTREE",
  is_primary: false,
  comment: "原注释",
  columns: [
    { column_name: "email", seq_in_index: 1, collation: "A", sub_part: null },
  ],
};
const originalTrigger: TriggerInfo = {
  name: "trg_old",
  event: "INSERT",
  timing: "BEFORE",
  table_name: "users",
  statement: "SET NEW.email = LOWER(NEW.email)",
  created: null,
  sql_mode: "",
  definer: "root@localhost",
  edit_blocked_reason: null,
};
const context = { connId: "conn-mysql", database: "myapp", table: "users" };
type EditorKind = "index" | "trigger";

function renderEditor(
  kind: EditorKind,
  edit = false,
  trigger: TriggerInfo = originalTrigger
) {
  const callbacks = { onCancel: vi.fn(), onSuccess: vi.fn() };
  const result = render(
    kind === "index" ? (
      <IndexEditor
        {...context}
        {...callbacks}
        tableColumns={columns}
        editingIndex={edit ? originalIndex : null}
      />
    ) : (
      <TriggerEditor
        {...context}
        {...callbacks}
        editingTrigger={edit ? trigger : null}
      />
    )
  );
  return { ...result, ...callbacks };
}

function getPreviewDialog() {
  return screen.findByRole("dialog", { name: "SQL 预览" });
}

function previewButton() {
  return screen.getByRole("button", { name: /SQL 预览/ });
}

function expectNoMutation() {
  expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).not.toEqual(
    expect.arrayContaining([expect.stringMatching(/^(create_|delete_|drop_)/)])
  );
}

async function fillLatestValues(kind: EditorKind, edit: boolean) {
  if (kind === "index") {
    fireEvent.change(screen.getByLabelText("索引名称"), {
      target: { value: "idx_latest" },
    });
    if (!edit) {
      await selectOption("第 1 列", "email varchar(255)");
    }
    fireEvent.change(screen.getByPlaceholderText("前缀长度"), {
      target: { value: "12" },
    });
    fireEvent.change(screen.getByLabelText("注释"), {
      target: { value: "最新注释" },
    });
  } else {
    fireEvent.change(screen.getByLabelText("触发器名称"), {
      target: { value: "trg_latest" },
    });
    await selectOption("触发时机", "AFTER (执行后)");
    await selectOption("触发事件", "UPDATE");
    fireEvent.change(screen.getByRole("textbox", { name: "触发器语句体" }), {
      target: { value: "BEGIN\n  SET NEW.email = LOWER(NEW.email);\nEND" },
    });
  }
}

function activateConnection(database_type: DatabaseType) {
  const connection = {
    connId: context.connId,
    config: {
      id: context.connId,
      name: "测试",
      host: "localhost",
      port: 3306,
      username: "u",
      database_type,
    },
  };
  useConnectionStore.setState({
    activeConnections: { [context.connId]: connection },
    activeConnId: context.connId,
    activeConnection: connection,
  });
}

describe("索引和触发器 SQL 预览", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue([]);
    activateConnection("mysql");
  });

  it.each([
    ["index", false],
    ["index", true],
    ["trigger", false],
    ["trigger", true],
  ] as const)(
    "%s 编辑模式 %s 预览最新表单及全部 SQL，保存使用相同定义",
    async (kind, edit) => {
      const statements = edit
        ? [
            `DROP ${kind.toUpperCase()} original_from_backend`,
            `CREATE ${kind.toUpperCase()} latest_from_backend`,
          ]
        : [`CREATE ${kind.toUpperCase()} latest_from_backend`];
      vi.mocked(invoke).mockImplementation(async (command) =>
        command === `preview_${kind}` ? statements : []
      );
      renderEditor(kind, edit);
      await fillLatestValues(kind, edit);
      fireEvent.click(previewButton());
      const preview = await getPreviewDialog();
      for (const statement of statements) {
        expect(
          await within(preview).findByText(
            (_, element) =>
              element?.tagName === "PRE" &&
              !!element.textContent?.includes(statement)
          )
        ).toBeVisible();
      }
      const request =
        kind === "index"
          ? {
              index_name: "idx_latest",
              index_type: "INDEX",
              index_method: edit ? "BTREE" : undefined,
              columns: [
                {
                  column_name: "email",
                  length: 12,
                  order: edit ? "ASC" : undefined,
                },
              ],
              comment: "最新注释",
            }
          : {
              name: "trg_latest",
              timing: "AFTER",
              event: "UPDATE",
              body: "BEGIN\n  SET NEW.email = LOWER(NEW.email);\nEND",
            };
      expect(invoke).toHaveBeenCalledWith(`preview_${kind}`, {
        ...context,
        request,
        originalName: edit ? (kind === "index" ? "idx_old" : "trg_old") : null,
      }, undefined);
      expectNoMutation();
      fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
      fireEvent.click(
        screen.getByRole("button", { name: edit ? /保\s*存/ : /创\s*建/ })
      );
      if (edit) {
        // 重建由后端一次完成，前端不能先单独删除旧对象。
        await waitFor(() =>
          expect(invoke).toHaveBeenCalledWith(
            `rebuild_${kind}`,
            {
              ...context,
              originalName: kind === "index" ? "idx_old" : "trg_old",
              request,
            },
            undefined
          )
        );
        expectNoMutation();
        return;
      }
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith(`create_${kind}`, {
          ...context,
          request,
        }, undefined)
      );
    }
  );

  it.each(["index", "trigger"] as const)(
    "%s 缺少名称时先校验，不发送预览请求",
    async (kind) => {
      renderEditor(kind);
      fireEvent.click(previewButton());
      await waitFor(() =>
        expect(
          screen.getByText(
            kind === "index" ? "请输入索引名称" : "请输入触发器名称"
          )
        ).toBeVisible()
      );
      expect(invoke).not.toHaveBeenCalled();
      expect(
        screen.queryByRole("dialog", { name: "SQL 预览" })
      ).not.toBeInTheDocument();
    }
  );

  it("在 SQL 预览中按 Esc 只关闭预览，不关闭外层编辑弹窗", async () => {
    const { onCancel } = renderEditor("index", true);
    fireEvent.click(previewButton());
    fireEvent.keyDown(await getPreviewDialog(), {
      key: "Escape",
      keyCode: 27,
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "SQL 预览" })
      ).not.toBeInTheDocument()
    );
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("触发器空语句体不发送预览请求", async () => {
    renderEditor("trigger", true);
    fireEvent.change(screen.getByRole("textbox", { name: "触发器语句体" }), {
      target: { value: "   " },
    });
    fireEvent.click(previewButton());
    await waitFor(() =>
      expect(screen.getByText("触发器语句体不能为空")).toBeVisible()
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each(["index", "trigger"] as const)(
    "%s 预览失败保留表单供继续编辑",
    async (kind) => {
      vi.mocked(invoke).mockRejectedValue("连接已断开");
      renderEditor(kind, true);
      await fillLatestValues(kind, true);
      fireEvent.click(previewButton());
      const preview = await getPreviewDialog();
      expect(await within(preview).findByText("连接已断开")).toBeVisible();
      expectNoMutation();
      fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
      expect(
        screen.getByLabelText(kind === "index" ? "索引名称" : "触发器名称")
      ).toHaveValue(kind === "index" ? "idx_latest" : "trg_latest");
      if (kind === "trigger")
        expect(
          screen.getByRole("textbox", { name: "触发器语句体" })
        ).toHaveValue("BEGIN\n  SET NEW.email = LOWER(NEW.email);\nEND");
    }
  );

  it.each(["index", "trigger"] as const)(
    "%s 关闭预览后忽略迟到结果",
    async (kind) => {
      let resolvePreview!: (sql: string[]) => void;
      vi.mocked(invoke).mockReturnValue(
        new Promise((resolve) => {
          resolvePreview = resolve;
        })
      );
      renderEditor(kind, true);
      fireEvent.click(previewButton());
      const preview = await getPreviewDialog();
      await waitFor(() => expect(invoke).toHaveBeenCalled());
      fireEvent.click(within(preview).getByRole("button", { name: "关闭" }));
      await act(async () => {
        resolvePreview(["CREATE late_result"]);
      });
      await waitFor(() =>
        expect(
          screen.queryByRole("dialog", { name: "SQL 预览" })
        ).not.toBeInTheDocument()
      );
      expectNoMutation();
    }
  );

  it.each([
    ["postgres", "原注释"],
    ["sqlserver", "原注释"],
    ["sqlite", undefined],
  ] as const)("%s 编辑索引时提交的注释为 %s", async (databaseType, comment) => {
    activateConnection(databaseType);
    const { onSuccess } = renderEditor("index", true);
    expect(screen.queryAllByLabelText("注释")).toHaveLength(comment ? 1 : 0);
    fireEvent.click(screen.getByRole("button", { name: /保\s*存/ }));
    await waitFor(() => expect(onSuccess).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith(
      "rebuild_index",
      {
        ...context,
        originalName: "idx_old",
        request: expect.objectContaining({ comment }),
      },
      undefined
    );
  });

  it("编辑 PostgreSQL 表达式索引时不改直接保存会原样提交表达式，且不附加排序", async () => {
    activateConnection("postgres");
    const onSuccess = vi.fn();
    const expression = "lower((name)::text)";
    render(
      <IndexEditor
        {...context}
        onCancel={vi.fn()}
        onSuccess={onSuccess}
        tableColumns={columns}
        editingIndex={{
          ...originalIndex,
          index_type: "GIN",
          columns: [
            {
              column_name: expression,
              seq_in_index: 1,
              collation: null,
              sub_part: null,
            },
          ],
        }}
      />
    );
    expect(screen.getByLabelText("第 1 列")).toHaveTextContent(expression);
    fireEvent.click(screen.getByRole("button", { name: /保\s*存/ }));
    await waitFor(() => expect(onSuccess).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith(
      "rebuild_index",
      {
        ...context,
        originalName: "idx_old",
        request: expect.objectContaining({
          columns: [
            { column_name: expression, length: undefined, order: undefined },
          ],
        }),
      },
      undefined
    );
  });

  it("编辑触发器时不改直接保存会原样提交语句体和名称", async () => {
    activateConnection("sqlite");
    const { onSuccess } = renderEditor("trigger", true, {
      ...originalTrigger,
      name: "trg-旧",
      statement: "WHEN NEW.id > 0 BEGIN SELECT 1; END",
    });
    fireEvent.click(screen.getByRole("button", { name: /保\s*存/ }));
    await waitFor(() => expect(onSuccess).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith(
      "rebuild_trigger",
      {
        ...context,
        originalName: "trg-旧",
        request: {
          name: "trg-旧",
          timing: "BEFORE",
          event: "INSERT",
          body: "WHEN NEW.id > 0 BEGIN SELECT 1; END",
        },
      },
      undefined
    );
  });

  it("前缀长度不是正整数时提示错误，不发送预览请求", async () => {
    renderEditor("index", true);
    fireEvent.change(screen.getByPlaceholderText("前缀长度"), {
      target: { value: "-3" },
    });
    fireEvent.click(previewButton());
    expect(await screen.findByText("前缀长度须为正整数")).toBeVisible();
    expect(invoke).not.toHaveBeenCalled();
  });
});
