import { fireEvent, render, screen } from "@testing-library/react";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import { IdleTimeoutSetting } from "../components/common/IdleTimeoutSetting";
import { useSettingsStore } from "../stores/settingsStore";

describe("IdleTimeoutSetting", () => {
  beforeAll(() => {
    // jsdom 未实现，Radix Select 打开时会滚动到选中项。
    Element.prototype.scrollIntoView ??= () => undefined;
  });

  beforeEach(() => {
    useSettingsStore.setState({ idleTimeoutMinutes: 0 });
  });

  it("展示当前值，选择后以数字写回 store", async () => {
    render(<IdleTimeoutSetting />);
    const trigger = screen.getByRole("combobox", { name: "空闲自动断开时间" });
    expect(trigger).toHaveTextContent("永不");

    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const option = await screen.findByRole("option", { name: "15 分钟" });
    fireEvent.keyDown(option, { key: "Enter" });

    expect(useSettingsStore.getState().idleTimeoutMinutes).toBe(15);
    expect(trigger).toHaveTextContent("15 分钟");
  });
});
