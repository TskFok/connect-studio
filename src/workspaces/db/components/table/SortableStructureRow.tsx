import {
  createContext,
  useContext,
  type CSSProperties,
  type HTMLAttributes,
} from "react";
import type {
  DraggableAttributes,
  DraggableSyntheticListeners,
} from "@dnd-kit/core";
import { useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { GripVertical } from "lucide-react";

interface DragHandleProps {
  setActivatorNodeRef: (element: HTMLElement | null) => void;
  attributes: DraggableAttributes;
  listeners: DraggableSyntheticListeners;
}

const DragHandleContext = createContext<DragHandleProps | null>(null);

/** 可上下拖动的表格行，须渲染在 SortableContext 内；只能从行内的手柄开始拖动。 */
export function SortableStructureRow({
  rowKey,
  style,
  children,
  ...props
}: HTMLAttributes<HTMLTableRowElement> & { rowKey: string }) {
  const {
    attributes,
    listeners,
    setNodeRef,
    setActivatorNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: rowKey });
  const rowStyle: CSSProperties = {
    ...style,
    transform: CSS.Transform.toString(transform),
    transition,
    ...(isDragging ? { position: "relative", zIndex: 1 } : {}),
  };
  return (
    <tr {...props} ref={setNodeRef} style={rowStyle}>
      <DragHandleContext.Provider
        value={{ setActivatorNodeRef, attributes, listeners }}
      >
        {children}
      </DragHandleContext.Provider>
    </tr>
  );
}

export function StructureDragHandle() {
  const handle = useContext(DragHandleContext);
  if (!handle) return null;
  return (
    <span
      ref={handle.setActivatorNodeRef}
      {...handle.attributes}
      {...handle.listeners}
      className="inline-flex cursor-grab touch-none rounded-sm text-muted-foreground ui-focus"
      title="拖拽调整顺序"
      aria-label="拖拽调整顺序"
    >
      <GripVertical className="h-3.5 w-3.5" aria-hidden="true" />
    </span>
  );
}
