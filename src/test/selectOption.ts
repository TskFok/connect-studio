import { fireEvent, screen } from "@testing-library/react";

// jsdom 未实现，Radix Select 打开时会滚动到选中项。
Element.prototype.scrollIntoView ??= () => undefined;

/** 用键盘在共享 Select 中选择一项；同名控件有多个时用 index 指定。 */
export async function selectOption(label: string, option: string | RegExp, index = 0) {
  fireEvent.keyDown(screen.getAllByRole("combobox", { name: label })[index]!, {
    key: "ArrowDown",
  });
  // 列表通常同步打开；先直接查询，使用假计时器的测试不必等待轮询。
  const item =
    screen.queryByRole("option", { name: option }) ??
    (await screen.findByRole("option", { name: option }));
  fireEvent.keyDown(item, { key: "Enter" });
}

/** 在可搜索下拉（SearchableSelect）中点选一项；同名控件有多个时用 index 指定。 */
export async function pickSearchable(label: string, option: string, index = 0) {
  fireEvent.click(screen.getAllByRole("combobox", { name: label })[index]!);
  fireEvent.click(await screen.findByRole("option", { name: option }));
}

/** 用键盘打开共享的下拉菜单（Radix 不响应合成的 click）。 */
export function openMenu(trigger: HTMLElement) {
  fireEvent.keyDown(trigger, { key: "Enter" });
}
