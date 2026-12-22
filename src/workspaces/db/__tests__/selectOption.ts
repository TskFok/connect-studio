import { fireEvent, screen } from "@testing-library/react";

// jsdom 未实现，Radix Select 打开时会滚动到选中项。
Element.prototype.scrollIntoView ??= () => undefined;

/** 用键盘在共享 Select 中选择一项。 */
export async function selectOption(label: string, option: string) {
  fireEvent.keyDown(screen.getByRole("combobox", { name: label }), {
    key: "ArrowDown",
  });
  fireEvent.keyDown(await screen.findByRole("option", { name: option }), {
    key: "Enter",
  });
}

/** 用键盘打开共享的下拉菜单（Radix 不响应合成的 click）。 */
export function openMenu(trigger: HTMLElement) {
  fireEvent.keyDown(trigger, { key: "Enter" });
}
