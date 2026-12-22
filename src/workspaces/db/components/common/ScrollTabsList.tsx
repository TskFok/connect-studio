import { useLayoutEffect, useRef, type ComponentProps } from "react";
import { TabsList } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";

/** 单行标签栏：标签过多时可横向滚动，并让当前标签始终可见。 */
export function ScrollTabsList({
  activeValue,
  className,
  ...props
}: ComponentProps<typeof TabsList> & { activeValue: string }) {
  const listRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    listRef.current
      ?.querySelector('[role="tab"][data-state="active"]')
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeValue]);

  return (
    <TabsList
      {...props}
      ref={listRef}
      className={cn(
        "flex h-auto min-w-0 flex-1 justify-start overflow-x-auto rounded-none bg-transparent p-0 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden",
        className
      )}
      // 普通鼠标滚轮只有纵向位移，这里用来横向滚动。
      onWheel={(event) => {
        if (event.deltaX === 0) event.currentTarget.scrollLeft += event.deltaY;
      }}
    />
  );
}
