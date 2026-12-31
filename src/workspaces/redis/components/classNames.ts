/**
 * Redis 各页面重复使用的版式类名。只收录三个以上文件共用的组合；
 * 控件外观由 `src/components/ui` 决定，不在这里定义。
 */

/** 标题上方的英文小标签。 */
export const eyebrowClass =
  "mb-1.5 mt-0 font-mono text-[10px] font-semibold uppercase leading-tight tracking-[0.12em] text-primary";

export const pageHeadingClass =
  "mb-5 flex items-start justify-between gap-5 [&_h2]:m-0 [&_h2]:text-xl [&_h2]:font-medium [&_h2]:tracking-tight";

export const pageDescriptionClass =
  "mb-0 mt-1.5 max-w-[66ch] text-xs leading-normal text-muted-foreground";

export const panelClass =
  "min-w-0 rounded-md border border-border bg-surface p-4 shadow-sm";

export const panelHeadingClass =
  "flex items-start justify-between gap-4 [&_:is(h2,h3)]:m-0 [&_:is(h2,h3)]:text-sm [&_:is(h2,h3)]:font-semibold";

/** 面板内的次级卡片。 */
export const cardClass =
  "grid min-w-0 gap-2.5 rounded-sm border border-border bg-surface-subtle p-3";

export const helpClass =
  "mb-0 mt-1.5 text-[11px] leading-normal text-muted-foreground";

/** 空数据与加载中的说明文字。 */
export const emptyTextClass =
  "mb-0 mt-4 text-xs leading-normal text-muted-foreground";

export const metaClass = "font-mono text-[11px] text-muted-foreground";

export const tagClass =
  "inline-block shrink-0 rounded-sm border border-border bg-accent px-2 py-1 font-mono text-[11px] leading-normal text-primary";

export const formActionsClass = "flex flex-wrap items-center gap-2";

export const itemListClass =
  "m-0 grid list-none gap-2 p-0 [&>li]:flex [&>li]:items-center [&>li]:justify-between [&>li]:gap-3 [&>li]:rounded-sm [&>li]:border [&>li]:border-border [&>li]:bg-surface-subtle [&>li]:p-2.5 [&>li]:text-xs [&_span]:text-[11px] [&_span]:text-muted-foreground [&_strong]:font-mono";

export const infoGridClass =
  "mx-0 mb-4 mt-0 grid grid-cols-4 gap-2.5 [&>div]:min-w-0 [&>div]:rounded-sm [&>div]:border [&>div]:border-border [&>div]:bg-surface-subtle [&>div]:px-2.5 [&>div]:py-2 [&_dd]:mx-0 [&_dd]:mb-0 [&_dd]:mt-1 [&_dd]:truncate [&_dd]:font-mono [&_dd]:text-[11px] [&_dt]:text-[11px] [&_dt]:text-muted-foreground";

export const tableWrapClass = "mt-4 max-w-full overflow-x-auto overscroll-x-contain";

export const tableClass =
  "w-full border-collapse text-xs tabular-nums [&_:is(th,td)]:border-b [&_:is(th,td)]:border-border [&_:is(th,td)]:px-2.5 [&_:is(th,td)]:py-2.5 [&_:is(th,td)]:text-left [&_:is(th,td)]:align-top [&_caption]:px-3 [&_caption]:py-2.5 [&_caption]:text-left [&_caption]:text-[11px] [&_caption]:text-muted-foreground [&_tbody_th]:font-medium [&_tbody_tr:last-child>*]:border-b-0 [&_thead_th]:whitespace-nowrap [&_thead_th]:bg-surface-subtle [&_thead_th]:text-[11px] [&_thead_th]:font-medium [&_thead_th]:text-muted-foreground";

export const codeBlockClass =
  "m-0 overflow-auto whitespace-pre-wrap rounded-sm border border-border bg-surface-subtle p-3 font-mono text-[11px] leading-relaxed [overflow-wrap:anywhere]";

/** 页面内的状态说明与错误说明，配合 `role="status"`、`role="alert"` 使用。 */
export const statusNoticeClass =
  "my-3 border-l-2 border-primary bg-surface-subtle px-3 py-2.5 text-xs leading-normal text-muted-foreground";

export const errorNoticeClass =
  "my-3 border-l-2 border-destructive bg-surface-subtle px-3 py-2.5 text-xs leading-normal text-muted-foreground";

export const dangerNoticeClass =
  "m-0 rounded-sm border border-destructive-border bg-destructive-soft px-3 py-2.5 text-xs leading-normal text-[var(--status-danger-text)]";

/** 页面级空状态。 */
export const emptyStateClass =
  "flex min-h-60 flex-col items-start justify-center rounded-md border border-dashed border-input bg-surface p-8 [&>h2]:m-0 [&>h2]:text-base [&>h2]:font-medium [&>p]:mb-5 [&>p]:mt-2 [&>p]:max-w-[60ch] [&>p]:text-xs [&>p]:leading-normal [&>p]:text-muted-foreground";

export const metricGridClass = "m-0 grid grid-cols-4 gap-2.5 max-[1080px]:grid-cols-2";

/** 指标卡片：第一个子元素是名称，第二个是数值。 */
export const metricCardClass =
  "grid min-h-[84px] min-w-0 content-between gap-2 rounded-md border border-border bg-surface p-3.5 shadow-sm [&>:first-child]:text-[11px] [&>:first-child]:text-muted-foreground [&>:last-child]:m-0 [&>:last-child]:truncate [&>:last-child]:font-mono [&>:last-child]:text-[15px] [&>:last-child]:font-semibold";

/** 指标与统计数据表：单元格不换行，由外层容器横向滚动。 */
export const dataTableClass = `${tableClass} min-w-[620px] [&_:is(th,td)]:whitespace-nowrap [&_:is(th,td)]:align-middle [&_td]:font-mono`;

export const fieldsetClass =
  "m-0 min-w-0 rounded-sm border border-border p-3 [&>legend]:px-1.5 [&>legend]:text-[11px] [&>legend]:text-muted-foreground";

/** 卡片标题行：标题 + 右侧命令名。 */
export const cardHeadingClass =
  "flex items-center justify-between gap-2.5 [&>h4]:m-0 [&>h4]:min-w-0 [&>h4]:text-sm [&>h4]:font-medium [&>h4]:[overflow-wrap:anywhere] [&>span]:font-mono [&>span]:text-[11px] [&>span]:text-primary";

/** 表格中的键值内容，限制宽度并保留换行。 */
export const valueCodeClass =
  "inline-block max-w-[min(360px,42vw)] overflow-hidden text-ellipsis whitespace-pre-wrap break-words align-top";

/** 分区标题行：标题与说明在左，操作在右。 */
export const sectionHeadingClass =
  "flex flex-wrap items-center justify-between gap-2.5 [&>div]:grid [&>div]:min-w-0 [&>div]:gap-1.5 [&_:is(h3,h4)]:m-0 [&_:is(h3,h4)]:text-sm [&_:is(h3,h4)]:font-semibold";

/** 正文说明。 */
export const noteClass =
  "m-0 text-xs leading-normal text-muted-foreground [overflow-wrap:anywhere]";

/** 最后一列为操作按钮的表格。 */
export const actionTableClass = `${tableClass} [&_:is(th,td):last-child]:w-px [&_:is(th,td):last-child]:whitespace-nowrap [&_td]:align-middle [&_th]:whitespace-nowrap`;

/** 带边框、可滚动的表格容器。 */
export const boxedTableWrapClass = "min-w-0 overflow-auto rounded-sm border border-border";
