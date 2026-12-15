// @vitest-environment jsdom
import { act, fireEvent, render } from "@testing-library/react";
import { useCallback, useRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSidebarResize } from "./useSidebarResize";

const STORAGE_KEY = "test.sidebar.width";

function TestHarness({
  defaultWidth = 220,
  minWidth = 180,
  maxWidth = 480,
  disabled = false,
}: {
  defaultWidth?: number;
  minWidth?: number;
  maxWidth?: number;
  disabled?: boolean;
}) {
  const sidebarRef = useRef<HTMLDivElement>(null);
  const onPreview = useCallback((next: number) => {
    if (sidebarRef.current) {
      sidebarRef.current.style.width = `${next}px`;
    }
  }, []);
  const { width, isDragging, onMouseDown, resetWidth } = useSidebarResize({
    storageKey: STORAGE_KEY,
    defaultWidth,
    minWidth,
    maxWidth,
    disabled,
    onPreview,
  });

  return (
    <div>
      <div ref={sidebarRef} data-testid="sidebar" style={{ width }} />
      <div
        role="separator"
        data-testid="resizer"
        data-dragging={String(isDragging)}
        aria-valuenow={width}
        onMouseDown={onMouseDown}
        onDoubleClick={resetWidth}
      />
    </div>
  );
}

describe("useSidebarResize", () => {
  beforeEach(() => {
    window.localStorage.clear();
    document.body.style.cursor = "";
    document.body.style.userSelect = "";
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("reads and clamps persisted width from localStorage", () => {
    window.localStorage.setItem(STORAGE_KEY, "999");
    const { getByTestId, unmount } = render(<TestHarness />);
    expect(getByTestId("sidebar").style.width).toBe("480px");
    expect(getByTestId("resizer")).toHaveAttribute("aria-valuenow", "480");
    unmount();

    window.localStorage.setItem(STORAGE_KEY, "60");
    const second = render(<TestHarness />);
    expect(second.getByTestId("sidebar").style.width).toBe("180px");
  });

  it("previews during drag, commits clamped width on mouseup, and resets on double-click", () => {
    let rafCallback: FrameRequestCallback | undefined;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafCallback = cb;
      return 1;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {
      rafCallback = undefined;
    });

    const { getByTestId } = render(<TestHarness />);
    const sidebar = getByTestId("sidebar");
    const resizer = getByTestId("resizer");

    fireEvent.mouseDown(resizer, { button: 0, clientX: 220 });
    expect(resizer).toHaveAttribute("data-dragging", "true");
    expect(document.body.style.cursor).toBe("col-resize");
    expect(document.body.style.userSelect).toBe("none");

    fireEvent.mouseMove(window, { clientX: 300 });
    act(() => {
      rafCallback?.(16);
    });
    expect(sidebar.style.width).toBe("300px");

    fireEvent.mouseMove(window, { clientX: 340 });
    fireEvent.mouseUp(window, { clientX: 340 });

    expect(resizer).toHaveAttribute("data-dragging", "false");
    expect(document.body.style.cursor).toBe("");
    expect(document.body.style.userSelect).toBe("");
    expect(sidebar.style.width).toBe("340px");
    expect(resizer).toHaveAttribute("aria-valuenow", "340");
    expect(window.localStorage.getItem(STORAGE_KEY)).toBe("340");

    fireEvent.doubleClick(resizer);
    expect(sidebar.style.width).toBe("220px");
    expect(window.localStorage.getItem(STORAGE_KEY)).toBe("220");
  });

  it("cancels and restores start width on window blur or becoming disabled", () => {
    let rafCallback: FrameRequestCallback | undefined;
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafCallback = cb;
      return 1;
    });

    const { getByTestId, rerender } = render(<TestHarness />);
    const sidebar = getByTestId("sidebar");
    const resizer = getByTestId("resizer");

    fireEvent.mouseDown(resizer, { button: 0, clientX: 220 });
    fireEvent.mouseMove(window, { clientX: 320 });
    act(() => {
      rafCallback?.(16);
    });
    expect(sidebar.style.width).toBe("320px");

    fireEvent.blur(window);
    expect(resizer).toHaveAttribute("data-dragging", "false");
    expect(sidebar.style.width).toBe("220px");
    expect(window.localStorage.getItem(STORAGE_KEY)).toBeNull();

    // Right click is ignored
    fireEvent.mouseDown(resizer, { button: 2, clientX: 220 });
    expect(resizer).toHaveAttribute("data-dragging", "false");

    // Becoming disabled mid-drag cancels cleanly
    fireEvent.mouseDown(resizer, { button: 0, clientX: 220 });
    fireEvent.mouseMove(window, { clientX: 310 });
    act(() => {
      rafCallback?.(16);
    });
    rerender(<TestHarness disabled={true} />);
    expect(resizer).toHaveAttribute("data-dragging", "false");
    expect(sidebar.style.width).toBe("220px");
  });
});
