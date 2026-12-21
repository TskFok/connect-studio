import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent,
} from "react";
import {
  CONSOLE_EDITOR_SPLIT_STORAGE_KEY,
  computeEditorFractionFromDrag,
  readStoredConsoleEditorFraction,
} from "../../lib/console-split";
import { lockPanelDragSelection } from "../../lib/panel-drag-selection";

/** 请求区与返回区之间的拖拽分栏：宽度比例持久化到 localStorage。 */
export function useConsoleSplitPane(isLgSplit: boolean) {
  const [editorFraction, setEditorFraction] = useState(readStoredConsoleEditorFraction);
  const [splitDragging, setSplitDragging] = useState(false);
  const splitRef = useRef<HTMLDivElement | null>(null);
  const splitDragRef = useRef<{ pointerId: number; startX: number; startFraction: number } | null>(null);
  const editorFractionRef = useRef(editorFraction);
  editorFractionRef.current = editorFraction;

  useEffect(() => {
    if (!splitDragging) {
      return;
    }

    return lockPanelDragSelection();
  }, [splitDragging]);

  const endSplitDrag = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = splitDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    splitDragRef.current = null;
    setSplitDragging(false);
    try {
      localStorage.setItem(CONSOLE_EDITOR_SPLIT_STORAGE_KEY, String(editorFractionRef.current));
    } catch {
      /* ignore */
    }
  }, []);

  const handleSplitPointerDown = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      if (!isLgSplit || event.button !== 0) {
        return;
      }

      event.preventDefault();

      splitDragRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startFraction: editorFractionRef.current,
      };
      setSplitDragging(true);
      event.currentTarget.setPointerCapture(event.pointerId);
    },
    [isLgSplit],
  );

  const handleSplitPointerMove = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = splitDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    const pane = splitRef.current;
    if (!pane) {
      return;
    }

    const width = pane.getBoundingClientRect().width;
    const next = computeEditorFractionFromDrag({
      startFraction: drag.startFraction,
      startClientX: drag.startX,
      currentClientX: event.clientX,
      containerWidth: width,
    });
    editorFractionRef.current = next;
    setEditorFraction(next);
  }, []);

  return {
    editorFraction,
    splitDragging,
    splitRef,
    endSplitDrag,
    handleSplitPointerDown,
    handleSplitPointerMove,
  };
}
