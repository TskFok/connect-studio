import type { KeyboardEvent } from "react";

/** 弹窗页签的左右方向键：循环切换，并把焦点移到新的页签。 */
export function handleTabKeys(event: KeyboardEvent<HTMLElement>, index: number, select: (index: number) => void): void {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  const tabs = event.currentTarget.parentElement!.children;
  const next = (index + (event.key === "ArrowRight" ? 1 : -1) + tabs.length) % tabs.length;
  select(next);
  (tabs[next] as HTMLElement).focus();
}
