import type { ReactElement } from "react";
import { act, render as renderBase } from "@testing-library/react";
import { expect, vi } from "vitest";
import { Toaster } from "@/components/ui/toaster";
import { REDIS_TOASTER_ID } from "../components/Toast";

/** 单独渲染 Redis 页面或部件，并挂载显示消息提示的容器（应用中由 RedisWorkspace 挂载）。 */
export function render(ui: ReactElement) {
  return renderBase(ui, {
    wrapper: ({ children }) => (
      <>
        {children}
        <Toaster id={REDIS_TOASTER_ID} theme="light" />
      </>
    ),
  });
}

/** 使用假定时器时，等待提示出现，或等待已关闭提示的退场动画结束。 */
export function settleToasts() {
  act(() => { vi.advanceTimersByTime(50); });
  act(() => { vi.advanceTimersByTime(250); });
}

/** 断言内容显示在消息提示中，而不是页面布局里。 */
export function expectInToast(element: HTMLElement) {
  expect(element.closest("[data-sonner-toast]")).toBeInTheDocument();
}

/** 断言“没有提示”之前调用：提示在下一个宏任务才显示，不等待会让断言提前通过。 */
export async function flushToasts() {
  await act(() => new Promise((resolve) => { setTimeout(resolve, 10); }));
}
