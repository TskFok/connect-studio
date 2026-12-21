import {
  useEffect,
  useState,
  useCallback,
  useRef,
  useLayoutEffect,
} from "react";
import {
  TABLE_HEIGHT_MIN,
  TABLE_HEIGHT_MAX,
  TABLE_RESIZE_BAR_HEIGHT,
  loadStoredUserTableHeight,
  saveUserTableHeight,
  clampUserTableHeight,
  isTrustedTableSlotMeasure,
  stabilizeTableSlotHeight,
  tableSlotMaxUserHeightOrNull,
  getLastTrustedTableSlotHeight,
  setLastTrustedTableSlotHeight,
} from "../tableDataUtils";

/**
 * 表格 slot 的高度测量与用户拖拽调整：自动模式撑满 slot，手动模式固定高度并持久化。
 */
export function useTableSlotHeight({
  tableContentActiveTab,
  connId,
  database,
  table,
}: {
  tableContentActiveTab: string;
  connId: string;
  database: string;
  table: string;
}) {
  // 表格容器 ref + 动态高度（配合 virtual 虚拟滚动）
  const tableSlotRef = useRef<HTMLDivElement>(null);
  const tableContainerRef = useRef<HTMLDivElement>(null);
  const [tableHeight] = useState(400);
  // 用户通过拖拽 resize bar 设定的表格高度（null 表示自动撑满）。持久化到 localStorage。
  const [userTableHeight, setUserTableHeight] = useState<number | null>(() =>
    loadStoredUserTableHeight()
  );
  const [isResizing, setIsResizing] = useState(false);
  const [tableSlotHeight, setTableSlotHeight] = useState<number>(() =>
    isTrustedTableSlotMeasure(getLastTrustedTableSlotHeight())
      ? getLastTrustedTableSlotHeight()
      : 0
  );
  const maxUserTableHeightRef = useRef<number>(TABLE_HEIGHT_MAX);
  /** 上一次可信的 slot 像素高度（用于 Tab 切回时前几帧读数为 0 的恢复） */
  const lastTrustedSlotHeightRef = useRef(
    isTrustedTableSlotMeasure(getLastTrustedTableSlotHeight())
      ? getLastTrustedTableSlotHeight()
      : 0
  );

  // 仅在「数据」Tab 可见时监听尺寸；读数不可信时不更新（见 TABLE_SLOT_MEASURE_TRUST_MIN）。
  useEffect(() => {
    if (tableContentActiveTab !== "data") return;
    const slot = tableSlotRef.current;
    if (!slot) return;
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      const raw = entry.contentRect.height;
      if (!isTrustedTableSlotMeasure(raw)) return;
      requestAnimationFrame(() => {
        setTableSlotHeight((prev) => {
          const next = stabilizeTableSlotHeight(prev, raw);
          if (isTrustedTableSlotMeasure(next)) {
            lastTrustedSlotHeightRef.current = next;
            setLastTrustedTableSlotHeight(next);
          }
          return next;
        });
      });
    });
    observer.observe(slot);
    return () => observer.disconnect();
  }, [tableContentActiveTab]);

  // Tab / 表上下文变化后主动测量；前几帧可能仍为 0，需 rAF 重试或回退到 lastTrusted。
  useLayoutEffect(() => {
    if (tableContentActiveTab !== "data") return;
    const SLOT_REMREASURE_MAX_FRAMES = 15;
    let cancelled = false;
    let frames = 0;

    const tick = () => {
      if (cancelled) return;
      const el = tableSlotRef.current;
      if (!el) return;
      const raw = el.getBoundingClientRect().height;
      if (isTrustedTableSlotMeasure(raw)) {
        lastTrustedSlotHeightRef.current = raw;
        setLastTrustedTableSlotHeight(raw);
        setTableSlotHeight((prev) => stabilizeTableSlotHeight(prev, raw));
        return;
      }
      frames += 1;
      if (frames < SLOT_REMREASURE_MAX_FRAMES) {
        requestAnimationFrame(tick);
      } else if (isTrustedTableSlotMeasure(lastTrustedSlotHeightRef.current)) {
        setTableSlotHeight(lastTrustedSlotHeightRef.current);
      }
    };

    tick();
    return () => {
      cancelled = true;
    };
  }, [tableContentActiveTab, connId, database, table]);

  // 表格 slot 高度变化时，更新用户可拖拽的最大高度（slotHeight - resizeBarHeight）。
  // tableSlotHeight 为 0 或未布局完成时不可更新：否则 max 会变成 TABLE_HEIGHT_MIN，手动高度会在后续渲染被错误 clamp。
  useEffect(() => {
    const maxInSlot = tableSlotMaxUserHeightOrNull(tableSlotHeight);
    if (maxInSlot == null) return;
    maxUserTableHeightRef.current = maxInSlot;
  }, [tableSlotHeight]);

  // 自动模式下表格高度 = slotHeight - resizeBarHeight（保证 bar 始终可见）
  const autoTableHeight = Math.max(
    TABLE_HEIGHT_MIN,
    (tableSlotHeight || tableHeight) - TABLE_RESIZE_BAR_HEIGHT
  );

  // 表格实际渲染高度：优先用用户拖拽设定的值（并按 slot 最大值 clamp），否则用自动高度
  const effectiveTableHeight =
    userTableHeight != null
      ? Math.min(userTableHeight, maxUserTableHeightRef.current)
      : autoTableHeight;

  // 拖拽 resize bar：mousedown 后跟踪 document 级 mousemove，松开时落地 localStorage
  const handleResizeStart = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      e.preventDefault();
      e.stopPropagation();
      const startY = e.clientY;
      const startHeight = effectiveTableHeight;
      setIsResizing(true);
      const onMouseMove = (mv: MouseEvent) => {
        const delta = mv.clientY - startY;
        const next = clampUserTableHeight(startHeight + delta);
        const maxInSlot = maxUserTableHeightRef.current;
        const nextInSlot = Math.min(next, maxInSlot);
        setUserTableHeight(nextInSlot);
      };
      const onMouseUp = () => {
        document.removeEventListener("mousemove", onMouseMove, true);
        document.removeEventListener("mouseup", onMouseUp, true);
        document.body.style.cursor = "";
        document.body.style.userSelect = "";
        setIsResizing(false);
        // useState 异步：用同步 ref 不可行，这里读最新 userTableHeight 由下方 effect 持久化
      };
      document.addEventListener("mousemove", onMouseMove, true);
      document.addEventListener("mouseup", onMouseUp, true);
      document.body.style.cursor = "row-resize";
      document.body.style.userSelect = "none";
    },
    [effectiveTableHeight]
  );

  // 双击 resize bar：重置为自动撑满模式
  const handleResizeReset = useCallback(() => {
    setUserTableHeight(null);
  }, []);

  // 持久化 userTableHeight 到 localStorage
  useEffect(() => {
    saveUserTableHeight(userTableHeight);
  }, [userTableHeight]);

  return {
    tableSlotRef,
    tableContainerRef,
    userTableHeight,
    isResizing,
    effectiveTableHeight,
    handleResizeStart,
    handleResizeReset,
  };
}
