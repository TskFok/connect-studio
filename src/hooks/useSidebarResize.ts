import { useCallback, useEffect, useRef, useState } from "react";
import type { MouseEventHandler } from "react";

export interface UseSidebarResizeOptions {
  storageKey: string;
  defaultWidth: number;
  minWidth: number;
  maxWidth: number;
  disabled?: boolean;
  /** 拖动过程中按帧预览 DOM，避免高频触发 React 重渲染；未提供时直接同步 state。 */
  onPreview?: (width: number) => void;
}

export interface UseSidebarResizeResult {
  width: number;
  isDragging: boolean;
  onMouseDown: MouseEventHandler<HTMLDivElement>;
  resetWidth: () => void;
}

interface ResizeSession {
  cancel: () => void;
}

export function clampSidebarWidth(
  value: number,
  minWidth: number,
  maxWidth: number,
): number {
  return Math.min(maxWidth, Math.max(minWidth, Math.round(value)));
}

export function readStoredSidebarWidth(
  storageKey: string,
  defaultWidth: number,
  minWidth: number,
  maxWidth: number,
): number {
  if (typeof window === "undefined") {
    return clampSidebarWidth(defaultWidth, minWidth, maxWidth);
  }
  try {
    const raw = window.localStorage.getItem(storageKey);
    const parsed = raw?.trim() ? Number(raw) : Number.NaN;
    return Number.isFinite(parsed)
      ? clampSidebarWidth(parsed, minWidth, maxWidth)
      : clampSidebarWidth(defaultWidth, minWidth, maxWidth);
  } catch {
    return clampSidebarWidth(defaultWidth, minWidth, maxWidth);
  }
}

export function writeStoredSidebarWidth(
  storageKey: string,
  width: number,
  minWidth: number,
  maxWidth: number,
): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(
      storageKey,
      String(clampSidebarWidth(width, minWidth, maxWidth)),
    );
  } catch {
    // 忽略受限环境下的存储写入失败。
  }
}

/** 共享侧边栏拖拽调宽 Hook：按帧预览 DOM、松手提交并持久化，双击可恢复默认宽度。 */
export function useSidebarResize({
  storageKey,
  defaultWidth,
  minWidth,
  maxWidth,
  disabled = false,
  onPreview,
}: UseSidebarResizeOptions): UseSidebarResizeResult {
  const [width, setWidth] = useState(() =>
    readStoredSidebarWidth(storageKey, defaultWidth, minWidth, maxWidth),
  );
  const [isDragging, setIsDragging] = useState(false);

  const widthRef = useRef(width);
  widthRef.current = width;
  const onPreviewRef = useRef(onPreview);
  onPreviewRef.current = onPreview;
  const sessionRef = useRef<ResizeSession | null>(null);

  useEffect(() => () => sessionRef.current?.cancel(), []);

  useEffect(() => {
    if (disabled) {
      sessionRef.current?.cancel();
    }
  }, [disabled]);

  const resetWidth = useCallback(() => {
    if (disabled) return;
    sessionRef.current?.cancel();
    const next = clampSidebarWidth(defaultWidth, minWidth, maxWidth);
    widthRef.current = next;
    onPreviewRef.current?.(next);
    setWidth(next);
    writeStoredSidebarWidth(storageKey, next, minWidth, maxWidth);
  }, [disabled, defaultWidth, minWidth, maxWidth, storageKey]);

  const onMouseDown = useCallback<MouseEventHandler<HTMLDivElement>>(
    (event) => {
      if (disabled || event.button !== 0 || sessionRef.current) return;
      event.preventDefault();

      const startX = event.clientX;
      const startWidth = widthRef.current;
      let lastWidth = startWidth;
      let frame: number | null = null;
      const previousCursor = document.body.style.cursor;
      const previousUserSelect = document.body.style.userSelect;

      const applyPreview = (nextWidth: number) => {
        if (onPreviewRef.current) {
          onPreviewRef.current(nextWidth);
        } else {
          setWidth(nextWidth);
        }
      };

      const clear = () => {
        sessionRef.current = null;
        if (frame !== null) {
          cancelAnimationFrame(frame);
          frame = null;
        }
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        window.removeEventListener("blur", onBlur);
        document.body.style.cursor = previousCursor;
        document.body.style.userSelect = previousUserSelect;
        setIsDragging(false);
      };

      const session: ResizeSession = {
        cancel: () => {
          clear();
          applyPreview(startWidth);
        },
      };

      const onMove = (moveEvent: MouseEvent) => {
        lastWidth = clampSidebarWidth(
          startWidth + moveEvent.clientX - startX,
          minWidth,
          maxWidth,
        );
        if (!onPreviewRef.current) {
          setWidth(lastWidth);
          return;
        }
        if (frame !== null) return;
        frame = requestAnimationFrame(() => {
          if (sessionRef.current !== session) return;
          frame = null;
          onPreviewRef.current?.(lastWidth);
        });
      };

      const onUp = () => {
        clear();
        applyPreview(lastWidth);
        if (lastWidth !== startWidth) {
          widthRef.current = lastWidth;
          setWidth(lastWidth);
          writeStoredSidebarWidth(storageKey, lastWidth, minWidth, maxWidth);
        }
      };

      const onBlur = () => session.cancel();

      sessionRef.current = session;
      setIsDragging(true);
      document.body.style.cursor = "col-resize";
      document.body.style.userSelect = "none";
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
      window.addEventListener("blur", onBlur);
    },
    [disabled, minWidth, maxWidth, storageKey],
  );

  return {
    width,
    isDragging,
    onMouseDown,
    resetWidth,
  };
}
