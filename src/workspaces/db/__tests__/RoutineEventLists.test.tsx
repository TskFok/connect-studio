import { act, fireEvent, screen } from "@testing-library/react";
import { render } from "../../../test/renderWithQueries";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EventList } from "../components/database/EventList";
import { RoutineList } from "../components/database/RoutineList";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import type { DatabaseType } from "../types";
import { renderToaster } from "./renderToaster";
import { selectOption } from "../../../test/selectOption";

vi.mock("../services/tauriCommands");

function connect(database_type: DatabaseType, read_only = false) {
  useConnectionStore.setState({
    activeConnection: {
      connId: "conn-1",
      config: {
        id: "conn-1",
        name: "测试",
        host: "localhost",
        port: 1,
        username: "u",
        database_type,
        read_only,
      },
    },
  });
}

describe("例程与事件列表", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    renderToaster();
    useDatabaseStore.setState({ selectedDatabase: "public" });
    vi.mocked(api.executeSql).mockResolvedValue({
      result_type: "select",
      columns: ["ro", "sro"],
      rows: [[0, 0]],
      affected_rows: null,
      message: "",
      execution_time_ms: 0,
    });
    const overload = (identity_arguments: string) => ({
      name: "add",
      routine_type: "FUNCTION",
      data_type: "integer",
      definer: "u",
      routine_comment: "",
      security_type: "INVOKER",
      created: null,
      last_altered: null,
      identity_arguments,
    });
    vi.mocked(api.listRoutines).mockResolvedValue([
      overload("a integer"),
      overload("a text"),
    ]);
    vi.mocked(api.dropRoutine).mockResolvedValue(undefined);
  });

  it("区分同名重载函数，确认后只删除所选的一个", async () => {
    connect("postgres");
    render(<RoutineList />);
    fireEvent.click(
      await screen.findByRole("button", { name: "删除例程 add(a text)" })
    );
    expect(api.dropRoutine).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "删除" }));
    });
    expect(api.dropRoutine).toHaveBeenCalledTimes(1);
    expect(api.dropRoutine).toHaveBeenCalledWith(
      "conn-1",
      "public",
      "add",
      "FUNCTION",
      "a text"
    );
    expect(
      await screen.findByText("已删除 FUNCTION「add(a text)」")
    ).toBeInTheDocument();
  });

  it("SQL Server 只能查看例程定义，不提供删除入口", async () => {
    connect("sqlserver");
    render(<RoutineList />);
    expect(
      await screen.findByRole("button", {
        name: "查看例程 add(a text) 的定义",
      })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /^删除例程/ })
    ).not.toBeInTheDocument();
  });

  it("按类型筛选时重新加载，选择全部后恢复", async () => {
    connect("postgres");
    render(<RoutineList />);
    await screen.findAllByText("add");
    await act(() => selectOption("例程类型", "仅函数"));
    expect(api.listRoutines).toHaveBeenLastCalledWith(
      "conn-1",
      "public",
      "FUNCTION"
    );
    await act(() => selectOption("例程类型", "全部"));
    expect(api.listRoutines).toHaveBeenLastCalledWith("conn-1", "public", null);
  });

  it("只读连接只能查看事件，不能启停或删除", async () => {
    connect("mysql", true);
    vi.mocked(api.listEvents).mockResolvedValue([
      {
        name: "cleanup",
        status: "ENABLED",
        event_type: "RECURRING",
        definer: "u",
        time_zone: "SYSTEM",
      } as Awaited<ReturnType<typeof api.listEvents>>[number],
    ]);
    vi.mocked(api.getEventDefinition).mockResolvedValue("CREATE EVENT cleanup");
    render(<EventList />);
    expect(
      await screen.findByRole("button", { name: "禁用事件 cleanup" })
    ).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "删除事件 cleanup" })
    ).toBeDisabled();
    fireEvent.click(
      screen.getByRole("button", { name: "查看事件 cleanup 的定义" })
    );
    expect(await screen.findByText("CREATE EVENT cleanup")).toBeInTheDocument();
  });
});
