/** 接口工作台多个面板重复使用的版式类名；控件外观由 `src/components/ui` 决定。 */

export const mutedTextClass = 'text-xs text-muted-foreground';

/** 侧栏面板的滚动区。 */
export const sidePanelClass = 'min-h-0 flex-1 overflow-y-auto overscroll-none p-3';

export const sidePanelHeaderClass =
  'mb-3 flex items-center justify-between gap-2 [&>h3]:text-[13.5px] [&>h3]:whitespace-nowrap [&>h3]:font-semibold';

/** 侧栏里可点击的请求条目，当前打开的条目用 `aria-current` 标出。 */
export const requestItemClass =
  'mb-1.5 flex cursor-pointer flex-col gap-1.5 rounded-md px-3 py-2.5 transition-colors hover:bg-[var(--side-hover)] aria-[current=true]:bg-[var(--side-active)] aria-[current=true]:shadow-[var(--pill-shadow)]';

/** 长列表行内的图标按钮。用原生按钮，避免逐行计算共享按钮的样式变体。 */
export const rowActionClass =
  'inline-flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-sm text-muted-foreground ui-focus hover:bg-accent hover:text-primary [&_svg]:size-3.5';

export const rowDangerActionClass =
  'inline-flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-sm text-muted-foreground ui-focus hover:bg-destructive-soft hover:text-destructive-hover [&_svg]:size-3.5';
