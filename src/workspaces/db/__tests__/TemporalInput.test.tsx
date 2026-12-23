import { useState } from "react";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TemporalInput } from "../components/table/TemporalInput";
import type { TemporalKind } from "../utils/temporalValue";

function renderField(initial: string, kind: TemporalKind) {
  const onChange = vi.fn();
  function Field() {
    const [value, setValue] = useState(initial);
    return (
      <TemporalInput
        kind={kind}
        label="字段值"
        value={value}
        onChange={(next) => {
          onChange(next);
          setValue(next);
        }}
      />
    );
  }
  render(<Field />);
  return { onChange, input: screen.getByRole("textbox", { name: "字段值" }) };
}

async function openPanel() {
  fireEvent.click(screen.getByRole("button", { name: /^字段值：选择/ }));
  return within(await screen.findByRole("dialog", { name: /^选择/ }));
}

type Panel = Awaited<ReturnType<typeof openPanel>>;
const click = (panel: Panel, name: string) =>
  fireEvent.click(panel.getByRole("button", { name }));
const pickTime = (panel: Panel, unit: string, value: string) =>
  fireEvent.click(
    within(panel.getByRole("listbox", { name: unit })).getByRole("option", {
      name: value,
    })
  );

describe("TemporalInput", () => {
  afterEach(() => vi.useRealTimers());

  it("选择时间后保存时分秒，不添加日期，保留微秒", async () => {
    const { input, onChange } = renderField("9:15:30.123456", "time");
    const panel = await openPanel();
    pickTime(panel, "时", "10");
    expect(onChange).not.toHaveBeenCalled();
    click(panel, "确定");
    expect(input).toHaveValue("10:15:30.123456");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
  });

  it("日期时间确认前不改写原值，确认后保留时分秒、微秒与时区", async () => {
    const { input, onChange } = renderField(
      "2026-09-22 12:34:56.123456+08:00",
      "datetime"
    );
    const panel = await openPanel();
    expect(panel.getByRole("button", { name: "2026-09-22" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    click(panel, "2026-09-25");
    pickTime(panel, "秒", "07");
    expect(onChange).not.toHaveBeenCalled();
    click(panel, "确定");
    expect(onChange).toHaveBeenCalledExactlyOnceWith(
      "2026-09-25 12:34:07.123456+08:00"
    );
    expect(input).toHaveValue("2026-09-25 12:34:07.123456+08:00");
  });

  it("按 Escape 关闭面板会放弃未确认的选择", async () => {
    const { onChange } = renderField("2026-09-22 12:34:56", "datetime");
    const panel = await openPanel();
    click(panel, "2026-09-25");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(onChange).not.toHaveBeenCalled();
    expect(
      (await openPanel()).getByRole("button", { name: "2026-09-22" })
    ).toHaveAttribute("aria-pressed", "true");
  });

  it.each([
    ["0000-00-00", "date"],
    ["infinity", "datetime"],
    ["26:30:00", "time"],
  ] as const)("面板无法表达的 %s 原样显示，打开面板不改写", async (value, kind) => {
    const { input, onChange } = renderField(value, kind);
    expect(input).toHaveValue(value);
    const panel = await openPanel();
    expect(panel.queryByRole("button", { pressed: true })).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("可直接输入任意文本，逐字保存", () => {
    const { input, onChange } = renderField("", "datetime");
    fireEvent.change(input, {
      target: { value: "2026-09-22 14:05:09.1234567 +08:00" },
    });
    expect(onChange).toHaveBeenCalledWith("2026-09-22 14:05:09.1234567 +08:00");
  });

  it("空值选择日期后时间默认为零点，未选择时不能确认", async () => {
    vi.setSystemTime(new Date(2026, 8, 21, 13, 14, 15));
    const { input } = renderField("", "datetime");
    const panel = await openPanel();
    expect(panel.getByRole("button", { name: "确定" })).toBeDisabled();
    expect(panel.queryByRole("button", { name: "清除" })).toBeNull();
    click(panel, "2026-09-22");
    click(panel, "确定");
    expect(input).toHaveValue("2026-09-22 00:00:00");
  });

  it.each([
    ["date", "今天", "2026-09-21"],
    ["time", "此刻", "13:14:15"],
    ["datetime", "此刻", "2026-09-21 13:14:15"],
  ] as const)("%s 的“%s”使用本地时刻", async (kind, name, expected) => {
    vi.setSystemTime(new Date(2026, 8, 21, 13, 14, 15));
    const { input } = renderField("", kind);
    click(await openPanel(), name);
    expect(input).toHaveValue(expected);
  });

  it("可以清除已有值", async () => {
    const { input } = renderField("2026-09-22", "date");
    click(await openPanel(), "清除");
    expect(input).toHaveValue("");
  });

  it("年份类型只选年份；日期可先跳到指定年份", async () => {
    const { input } = renderField("2026", "year");
    const panel = await openPanel();
    click(panel, "前 12 年");
    click(panel, "2012");
    expect(input).toHaveValue("2012");
  });

  it("日期面板可切换年份与月份，月末自动收敛", async () => {
    const { input } = renderField("2024-02-29", "date");
    const panel = await openPanel();
    click(panel, "2024年");
    click(panel, "2023");
    expect(panel.getByText("2月")).toBeInTheDocument();
    click(panel, "上个月");
    click(panel, "2023-01-31");
    expect(input).toHaveValue("2023-01-31");
  });

  it("方向键移动日期并跨月，焦点跟随", async () => {
    renderField("2026-09-30", "date");
    const panel = await openPanel();
    const start = panel.getByRole("button", { name: "2026-09-30" });
    expect(start).toHaveFocus();
    fireEvent.keyDown(start, { key: "ArrowRight" });
    expect(panel.getByRole("button", { name: "2026-10-01" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "PageUp" });
    expect(panel.getByRole("button", { name: "2026-09-01" })).toHaveFocus();
  });

  it("上下键调整时分秒并首尾循环", async () => {
    const { input } = renderField("23:00:59", "time");
    const panel = await openPanel();
    const hour = panel.getByRole("listbox", { name: "时" });
    expect(hour).toHaveFocus();
    fireEvent.keyDown(hour, { key: "ArrowDown" });
    fireEvent.keyDown(panel.getByRole("listbox", { name: "分" }), {
      key: "ArrowUp",
    });
    click(panel, "确定");
    expect(input).toHaveValue("00:59:59");
  });
});
