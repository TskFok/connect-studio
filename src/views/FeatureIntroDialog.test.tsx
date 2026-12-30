import { cleanup, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getAppVersion } from "../utils/appVersion";
import { FEATURE_TOPICS } from "./featureTopics";
import { renderShell } from "./testing/renderShell";

const isOpen = () => document.querySelector<HTMLDialogElement>("#introDialog")!.open;

beforeEach(async () => {
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  await renderShell();
  fireEvent.click(screen.getByRole("button", { name: "功能介绍" }));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("从顶栏打开，显示版本号并覆盖顶栏的全部工作台", () => {
  const dialog = screen.getByRole("dialog", { name: "功能介绍" });
  expect(isOpen()).toBe(true);
  expect(within(dialog).getByText(`v${getAppVersion()}`)).toBeInTheDocument();
  const workspaces = Array.from(
    document.querySelectorAll<HTMLElement>("#wsNav button"), (button) => button.dataset.ws,
  );
  expect(FEATURE_TOPICS.map((topic) => topic.id)).toEqual([...workspaces, "common"]);
});

it("切换分类时更新内容，方向键可循环切换", () => {
  for (const topic of FEATURE_TOPICS) {
    fireEvent.click(screen.getByRole("tab", { name: topic.label }));
    const panel = screen.getByRole("tabpanel", { name: topic.label });
    expect(panel).toHaveTextContent(topic.summary);
    for (const section of topic.sections) {
      expect(within(panel).getByRole("heading", { name: section.title })).toBeInTheDocument();
    }
  }
  expect(screen.getByText("⌘ K")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "打开日志目录" })).toBeInTheDocument();
  fireEvent.keyDown(screen.getByRole("tab", { name: "通用" }), { key: "ArrowRight" });
  expect(screen.getByRole("tab", { name: "终端" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("tab", { name: "终端" })).toHaveFocus();
});

it("关闭后重新打开回到第一个分类", () => {
  fireEvent.click(screen.getByRole("tab", { name: "接口" }));
  fireEvent.click(screen.getByRole("button", { name: "关闭功能介绍" }));
  expect(isOpen()).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "功能介绍" }));
  expect(screen.getByRole("tab", { name: "终端" })).toHaveAttribute("aria-selected", "true");
});
