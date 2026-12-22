import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DataTaskPreviewView } from "../components/dataTasks/DataSyncPreview";
import { getDataTaskDiff } from "../services/dataTasks";
import { TARGET_SCOPE_RISK } from "../utils/dataTaskCapabilities";
import { dataPreview } from "./dataTaskFixtures";
vi.mock("../services/dataTasks", () => ({
  getDataTaskDiff: vi.fn().mockResolvedValue({ items: [], next_cursor: null }),
}));
it("镜像空源必须确认范围、删除数量和清空风险，计数无精度损失", async () => {
  const onAcceptedChange = vi.fn();
  await act(async () => {
    render(
      <DataTaskPreviewView
        preview={dataPreview}
        accepted={[]}
        onAcceptedChange={onAcceptedChange}
      />
    );
  });
  expect(screen.getAllByText(/9,007,199,254,740,993/)[0]).toBeInTheDocument();
  expect(screen.getByLabelText(/空源将清空/)).toBeInTheDocument();
  fireEvent.click(screen.getByLabelText(/确认目标范围/));
  expect(onAcceptedChange).toHaveBeenCalledWith([TARGET_SCOPE_RISK]);
});

it("行差异按游标翻页，并标明截断的值", async () => {
  const value = (display: string, truncated = false) => ({
    value_type: "text",
    display,
    original_bytes: "2048",
    truncated,
  });
  vi.mocked(getDataTaskDiff)
    .mockResolvedValueOnce({
      plan_id: "p",
      table_id: "table",
      items: [
        {
          operation: "update",
          key: [value("k1")],
          changes: [
            { column: "name", old: value("旧"), new: value("新", true) },
          ],
        },
      ],
      next_cursor: "c2",
    })
    .mockResolvedValueOnce({
      plan_id: "p",
      table_id: "table",
      items: [{ operation: "delete", key: [value("k2")], changes: [] }],
      next_cursor: null,
    });
  render(
    <DataTaskPreviewView
      preview={dataPreview}
      accepted={[]}
      onAcceptedChange={vi.fn()}
    />
  );
  expect(await screen.findByText("text: k1")).toBeInTheDocument();
  expect(
    screen.getByText(/name：text: 旧 → text: 新（已截断，原始 2,048 字节）/)
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "第一页" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "下一页" }));
  expect(await screen.findByText("text: k2")).toBeInTheDocument();
  expect(getDataTaskDiff).toHaveBeenLastCalledWith("p", "table", "c2");
  expect(screen.queryByText("text: k1")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "下一页" })).toBeDisabled();
});
