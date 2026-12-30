import { act } from "@testing-library/react";

/**
 * 执行操作，并等待已就绪的读取显示到界面。
 * react-query 在之后的宏任务才发出通知；逐个等待宏任务，先安排的必定先执行，不受机器负载影响。
 */
export function settle(action: () => void = () => undefined) {
  return act(async () => {
    action();
    for (let turn = 0; turn < 5; turn += 1) {
      await new Promise((resolve) => setTimeout(resolve));
    }
  });
}
