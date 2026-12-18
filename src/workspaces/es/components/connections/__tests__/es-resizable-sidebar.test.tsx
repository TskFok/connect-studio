// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ES_HOME_SIDEBAR_WIDTH_DEFAULT,
  ES_HOME_SIDEBAR_WIDTH_MAX,
  ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY,
  EsResizableSidebar,
} from "../es-resizable-sidebar";

function renderSidebar() {
  render(
    <EsResizableSidebar>
      <div>content</div>
    </EsResizableSidebar>,
  );
  return {
    aside: screen.getByRole("complementary", { name: "Elasticsearch 侧边栏" }),
    resizer: screen.getByRole("separator", { name: /拖动调整侧边栏宽度/ }),
  };
}

describe("EsResizableSidebar", () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      cb(0);
      return 1;
    });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("默认宽度渲染，并读取已保存的宽度", () => {
    const first = renderSidebar();
    expect(first.aside.style.width).toBe(`${ES_HOME_SIDEBAR_WIDTH_DEFAULT}px`);
    cleanup();

    window.localStorage.setItem(ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY, "320");
    const second = renderSidebar();
    expect(second.aside.style.width).toBe("320px");
  });

  it("拖动分隔条调整宽度并持久化，超出上限时被夹住", () => {
    const { aside, resizer } = renderSidebar();

    fireEvent.mouseDown(resizer, { button: 0, clientX: 100 });
    act(() => {
      fireEvent.mouseMove(window, { clientX: 160 });
    });
    expect(aside.style.width).toBe(`${ES_HOME_SIDEBAR_WIDTH_DEFAULT + 60}px`);
    act(() => {
      fireEvent.mouseUp(window, { clientX: 160 });
    });
    expect(window.localStorage.getItem(ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY)).toBe(
      String(ES_HOME_SIDEBAR_WIDTH_DEFAULT + 60),
    );
    expect(resizer.getAttribute("aria-valuenow")).toBe(String(ES_HOME_SIDEBAR_WIDTH_DEFAULT + 60));

    fireEvent.mouseDown(resizer, { button: 0, clientX: 0 });
    act(() => {
      fireEvent.mouseMove(window, { clientX: 2000 });
      fireEvent.mouseUp(window, { clientX: 2000 });
    });
    expect(aside.style.width).toBe(`${ES_HOME_SIDEBAR_WIDTH_MAX}px`);
  });

  it("双击分隔条恢复默认宽度", () => {
    window.localStorage.setItem(ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY, "360");
    const { aside, resizer } = renderSidebar();

    fireEvent.doubleClick(resizer);
    expect(aside.style.width).toBe(`${ES_HOME_SIDEBAR_WIDTH_DEFAULT}px`);
    expect(window.localStorage.getItem(ES_HOME_SIDEBAR_WIDTH_STORAGE_KEY)).toBe(
      String(ES_HOME_SIDEBAR_WIDTH_DEFAULT),
    );
  });
});
