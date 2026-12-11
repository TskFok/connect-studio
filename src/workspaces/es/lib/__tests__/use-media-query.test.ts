import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ES_DESKTOP_QUERY, useMediaQuery } from "../use-media-query";

afterEach(() => vi.unstubAllGlobals());

it("缺少 matchMedia 时使用窄屏布局", () => {
  vi.stubGlobal("matchMedia", undefined);
  const { result } = renderHook(() => useMediaQuery(ES_DESKTOP_QUERY));
  expect(result.current).toBe(false);
});

it.each(["event", "legacy"])("订阅媒体查询及移除监听 (%s)", (api) => {
  const add = vi.fn();
  const remove = vi.fn();
  const media = api === "event"
    ? { matches: true, addEventListener: add, removeEventListener: remove }
    : { matches: true, addListener: add, removeListener: remove };
  vi.stubGlobal("matchMedia", vi.fn(() => media));

  const { result, unmount } = renderHook(() => useMediaQuery(ES_DESKTOP_QUERY));
  const args = add.mock.calls[0];
  expect(result.current).toBe(true);

  media.matches = false;
  act(() => args.at(-1)());
  expect(result.current).toBe(false);
  unmount();
  expect(remove).toHaveBeenCalledWith(...args);
});
