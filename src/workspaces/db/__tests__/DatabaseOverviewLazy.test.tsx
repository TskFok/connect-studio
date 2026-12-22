import {
  act,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DatabaseOverview } from "../components/database/DatabaseOverview";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import * as api from "../services/tauriCommands";
const loads = vi.hoisted(() => ({ routines: 0, events: 0 }));
vi.mock("../services/tauriCommands");
vi.mock("../components/database/RoutineList", () => {
  loads.routines++;
  return { RoutineList: () => <input aria-label="例程内容" /> };
});
vi.mock("../components/database/EventList", () => {
  loads.events++;
  return { EventList: () => <input aria-label="事件内容" /> };
});
it("仅激活例程/事件标签时加载模块，切回时保留实例", async () => {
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
      connId: "lazy-test",
      config: {
        id: "lazy-test",
        name: "测试",
        host: "localhost",
        port: 3306,
        username: "root",
        database_type: "mysql",
      },
    },
  });
  useDatabaseStore.setState({
    selectedDatabase: "app_db",
    tables: { app_db: [] },
    treeLoading: false,
  });
  render(<DatabaseOverview />);
  await act(async () => {});
  expect(loads).toEqual({ routines: 0, events: 0 });
  const activate = (name: RegExp) =>
    fireEvent.mouseDown(screen.getByRole("tab", { name }), { button: 0 });

  activate(/例程/);
  const routines = await screen.findByLabelText("例程内容");
  fireEvent.change(routines, { target: { value: "已浏览" } });
  expect(loads).toEqual({ routines: 1, events: 0 });
  activate(/事件/);
  expect(await screen.findByLabelText("事件内容")).toBeInTheDocument();
  expect(loads).toEqual({ routines: 1, events: 1 });
  activate(/例程/);
  expect(screen.getByLabelText("例程内容")).toHaveValue("已浏览");
  expect(loads.routines).toBe(1);
});
