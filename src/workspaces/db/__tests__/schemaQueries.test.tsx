import { act, fireEvent, render, screen } from "@testing-library/react";
import type { ComponentType } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CreateTableSql } from "../components/database/CreateTableSql";
import { EventList } from "../components/database/EventList";
import { RoutineList } from "../components/database/RoutineList";
import { TableInspectorDrawer } from "../components/database/TableInspectorDrawer";
import { ForeignKeyList } from "../components/foreignKey/ForeignKeyList";
import { IndexList } from "../components/index/IndexList";
import { TriggerList } from "../components/trigger/TriggerList";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import type {
  ColumnInfo,
  EventInfo,
  ForeignKeyInfo,
  IndexInfo,
  RoutineInfo,
  TableInfo,
  TriggerInfo,
} from "../types";

vi.mock("../services/tauriCommands");
vi.mock("../components/common/SqlBlock", () => ({
  SqlBlock: ({ sql }: { sql: string }) => <pre>{sql}</pre>,
}));

/** 执行操作，并等待读取完成、结果通知到界面；react-query 在之后的宏任务才发出通知。 */
function settle(action: () => void) {
  return act(async () => {
    action();
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
}

/** 每次调用都等待用例决定返回顺序。 */
function deferCalls<T>(mock: (...args: never[]) => Promise<T>) {
  const calls: { resolve: (value: T) => void; reject: (e: unknown) => void }[] =
    [];
  vi.mocked(mock).mockImplementation(
    () =>
      new Promise<T>((resolve, reject) => {
        calls.push({ resolve, reject });
      })
  );
  return calls;
}

const index = (name: string) =>
  ({ name, index_type: "BTREE", unique: false, is_primary: false, columns: [] }) as
    unknown as IndexInfo;
const trigger = (name: string) =>
  ({ name, timing: "AFTER", event: "INSERT", statement: "" }) as TriggerInfo;
const foreignKey = (name: string) =>
  ({
    constraint_name: name,
    table_schema: "s",
    table_name: "t",
    column_names: [],
    referenced_column_names: [],
  }) as unknown as ForeignKeyInfo;
const event = (name: string) => ({ name, status: "ENABLED" }) as EventInfo;
const routine = (name: string) =>
  ({ name, routine_type: "FUNCTION", identity_arguments: "" }) as RoutineInfo;

const lists: {
  label: string;
  component: ComponentType;
  mock: (...args: never[]) => Promise<unknown>;
  result: (name: string) => unknown;
}[] = [
  { label: "索引", component: IndexList, mock: api.listIndexes, result: (n) => [index(n)] },
  { label: "触发器", component: TriggerList, mock: api.listTriggers, result: (n) => [trigger(n)] },
  { label: "外键", component: ForeignKeyList, mock: api.listForeignKeys, result: (n) => [foreignKey(n)] },
  { label: "事件", component: EventList, mock: api.listEvents, result: (n) => [event(n)] },
  { label: "例程", component: RoutineList, mock: api.listRoutines, result: (n) => [routine(n)] },
  { label: "建表语句", component: CreateTableSql, mock: api.getTableDefinition, result: (n) => n },
];

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(api.executeSql).mockResolvedValue({
    result_type: "select",
    columns: ["ro", "sro"],
    rows: [[0, 0]],
    affected_rows: null,
    message: "",
    execution_time_ms: 0,
  });
  useConnectionStore.setState({
    activeConnection: {
      connId: "conn-1",
      config: {
        id: "conn-1",
        name: "测试",
        host: "localhost",
        port: 1,
        username: "u",
        database_type: "mysql",
      },
    },
  });
  useDatabaseStore.setState({
    selectedDatabase: "旧库",
    selectedTable: "旧表",
    tableStructure: null,
  });
});

describe.each(lists)("$label的读取", ({ component: List, mock, result }) => {
  it("切换后不显示先前库表的数据，迟到的响应也不覆盖新数据", async () => {
    const calls = deferCalls(mock);
    render(<List />);
    await settle(() => calls[0]!.resolve(result("old_object")));
    expect(screen.getAllByText("old_object").length).toBeGreaterThan(0);

    act(() =>
      useDatabaseStore.setState({ selectedDatabase: "慢库", selectedTable: "慢表" })
    );
    // 此时操作列的删除会作用于新的库表。
    expect(screen.queryByText("old_object")).toBeNull();
    act(() =>
      useDatabaseStore.setState({ selectedDatabase: "新库", selectedTable: "新表" })
    );
    await settle(() => calls[2]!.resolve(result("new_object")));
    await settle(() => calls[1]!.resolve(result("slow_object")));
    expect(screen.getAllByText("new_object").length).toBeGreaterThan(0);
    expect(screen.queryByText("slow_object")).toBeNull();
  });

  it("刷新时读取最新数据，较早的响应不覆盖它", async () => {
    const calls = deferCalls(mock);
    render(<List />);
    await settle(() => calls[0]!.resolve(result("first")));
    const refresh = screen.getByRole("button", { name: /^刷新/ });
    await settle(() => fireEvent.click(refresh));
    expect(screen.getAllByText("first").length).toBeGreaterThan(0);
    await settle(() => fireEvent.click(refresh));
    // 部分列表在读取期间禁用刷新按钮，此时只有一次读取。
    const [, second, third] = calls;
    if (third) await settle(() => third.resolve(result("latest")));
    await settle(() => second!.resolve(result(third ? "outdated" : "latest")));
    expect(screen.getAllByText("latest").length).toBeGreaterThan(0);
    expect(screen.queryByText("outdated")).toBeNull();
  });
});

it("读取失败时显示原因，关闭后重新读取仍会再次提示", async () => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  const calls = deferCalls(api.listIndexes);
  render(<IndexList />);
  await settle(() => calls[0]!.reject("连接已断开"));
  expect(screen.getByRole("alert")).toHaveTextContent("连接已断开");
  fireEvent.click(screen.getByRole("button", { name: "关闭提示" }));
  expect(screen.queryByRole("alert")).toBeNull();
  await settle(() => fireEvent.click(screen.getByRole("button", { name: "刷新索引列表" })));
  await settle(() => calls[1]!.reject("连接已断开"));
  expect(screen.getByRole("alert")).toHaveTextContent("连接已断开");
});

it("表结构变化后重新读取索引", async () => {
  const calls = deferCalls(api.listIndexes);
  render(<IndexList />);
  await settle(() => calls[0]!.resolve([index("PRIMARY")]));
  await settle(() => useDatabaseStore.setState({ tableStructure: [] }));
  expect(calls).toHaveLength(2);
  await settle(() => calls[1]!.resolve([index("idx_new")]));
  expect(screen.getByText("idx_new")).toBeVisible();
});

describe("表预览", () => {
  const drawer = (name: string) => (
    <TableInspectorDrawer
      connId="conn-1"
      database="库"
      table={{ name, table_type: "BASE TABLE", rows: null } as TableInfo}
      canViewIndexes
      canViewDdl
      canExportSql={false}
      onClose={() => undefined}
      onOpenData={() => undefined}
      onOpenStructure={() => undefined}
      onExportSql={() => undefined}
    />
  );
  const openTab = (name: string) =>
    settle(() => fireEvent.click(screen.getByRole("tab", { name })));
  const field = (name: string) =>
    ({ name, column_type: "int", nullable: true, default_value: null }) as
      unknown as ColumnInfo;

  it("已读取的标签页不重复读取，切换表后重新读取", async () => {
    const fields = deferCalls(api.getTableStructure);
    const ddl = deferCalls(api.getTableDefinition);
    const { rerender } = render(drawer("a"));
    await settle(() => fields[0]!.resolve([field("a_id")]));
    await openTab("DDL");
    await settle(() => ddl[0]!.resolve("CREATE TABLE a"));
    await openTab("字段");
    await openTab("DDL");
    expect(fields).toHaveLength(1);
    expect(ddl).toHaveLength(1);
    rerender(drawer("b"));
    expect(ddl).toHaveLength(2);
    expect(screen.queryByText("CREATE TABLE a")).toBeNull();
  });

  it("读取中或读取失败时切到其他标签页，不影响其他标签页的显示", async () => {
    const fields = deferCalls(api.getTableStructure);
    const ddl = deferCalls(api.getTableDefinition);
    const { container } = render(drawer("a"));
    await settle(() => fields[0]!.resolve([field("a_id")]));
    await openTab("DDL");
    await openTab("字段");
    expect(container.querySelector('[aria-busy="true"]')).toBeNull();
    await openTab("DDL");
    await settle(() => ddl.at(-1)!.reject("没有权限"));
    expect(screen.getByText("没有权限")).toBeVisible();
    await openTab("字段");
    expect(screen.getByText("a_id")).toBeVisible();
    expect(screen.queryByText("没有权限")).toBeNull();
  });
});
