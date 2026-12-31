import * as React from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import { cn } from "@/lib/utils";
import { Button } from "./button";
import { WorkspaceVisibleContext } from "./workspace-visible";

export interface WorkspaceDialogProps {
  open: boolean;
  title: string;
  description?: React.ReactNode;
  panelClassName?: string;
  onClose: () => void;
  /** 提供后，在弹窗内按 Enter 等同于确认（多行输入框与按钮除外）。 */
  onConfirm?: () => void;
  confirmDisabled?: boolean;
  /** 为 false 时隐藏关闭按钮，并忽略 Escape 与遮罩点击，用于提交中的弹窗。 */
  dismissible?: boolean;
  /** 右上角关闭按钮的读屏名称，用于说明关闭的后果。 */
  closeLabel?: string;
  children: React.ReactNode;
  footer?: React.ReactNode;
}

/**
 * 工作台内的受控弹窗：标题 + 正文 + 底部操作。
 *
 * 与 `Dialog` 原语的区别在于归属：它渲染在调用处（工作台根节点内），随工作台一起显隐，
 * 且使用 Radix 的非模态模式，不锁定宿主。弹窗打开时用户仍可用命令面板切换工作台，
 * 模态模式的焦点陷阱和 body 点击锁定会使命令面板和其他工作台无法操作。
 */
export function WorkspaceDialog({ open, ...props }: WorkspaceDialogProps) {
  return open ? <OpenWorkspaceDialog {...props} /> : null;
}

/**
 * 弹窗面板。`layered` 为 false 时节点留在页面上，但对 Radix 而言视为已移除。
 *
 * Radix 的弹层顺序是全应用共用的，只有最上层响应 Escape。工作台隐藏后仍保持挂载，若不退出，
 * 其他工作台的 Escape 会关掉看不见的弹窗。Radix 没有对应选项，但以 ref 登记和移除弹层。
 */
function LayerPanel({ layered, ref, ...props }: React.ComponentProps<"div"> & { layered: boolean }) {
  const panel = React.useRef<HTMLDivElement>(null);
  // Radix 每次渲染都可能传入新的 ref，只在 layered 变化时登记，避免反复进出弹层顺序。
  const register = React.useEffectEvent((node: HTMLDivElement | null) => {
    if (typeof ref === "function") ref(node);
    else if (ref) ref.current = node;
  });
  React.useLayoutEffect(() => {
    if (!layered) return;
    register(panel.current);
    return () => register(null);
  }, [layered]);
  return <div {...props} ref={panel} />;
}

function OpenWorkspaceDialog({
  title,
  description,
  panelClassName,
  onClose,
  onConfirm,
  confirmDisabled = false,
  dismissible = true,
  closeLabel = "关闭弹窗",
  children,
  footer,
}: Omit<WorkspaceDialogProps, "open">) {
  // 须在挂载前读取：内容里的 autoFocus 会在提交阶段抢先移走焦点。
  const [previousFocus] = React.useState(() => document.activeElement);

  const visible = React.useContext(WorkspaceVisibleContext);
  const everHidden = React.useRef(!visible);
  React.useEffect(() => {
    if (!visible) everHidden.current = true;
  }, [visible]);

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const target = event.target;
    if (event.key === "Escape") {
      // 关闭由 Radix 处理；不再上冒，避免嵌套时连同外层弹窗一起关闭。
      event.stopPropagation();
      return;
    }
    if (
      event.key !== "Enter" ||
      !onConfirm ||
      confirmDisabled ||
      event.defaultPrevented ||
      event.nativeEvent.isComposing ||
      // WebKit 用 Enter 上屏候选词时 isComposing 已为 false，只能靠 229 识别。
      event.keyCode === 229 ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey ||
      event.shiftKey ||
      // 下拉菜单等 Portal 内容的事件也会沿 React 树冒泡到这里。
      !(target instanceof Node && event.currentTarget.contains(target)) ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLButtonElement
    ) {
      return;
    }
    event.preventDefault();
    // 长按 Enter 打开弹窗后，后续的重复按键会落到面板上，不能算作确认。
    if (!event.repeat) onConfirm();
  };

  return (
    <DialogPrimitive.Root
      open
      modal={false}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <div
        className="fixed inset-0 z-50 overflow-y-auto bg-overlay p-4 sm:flex sm:items-center sm:justify-center"
        onClick={(event) => {
          if (dismissible && event.target === event.currentTarget) onClose();
        }}
      >
        <DialogPrimitive.Content
          asChild
          aria-modal="true"
          {...(description ? {} : { "aria-describedby": undefined })}
          onKeyDown={handleKeyDown}
          onOpenAutoFocus={(event) => {
            // 聚焦面板而不是第一个按钮，否则 Enter 会触发“关闭”。
            event.preventDefault();
            // 随工作台重新显示时 Radix 会再次触发，此时不移动焦点。
            if (everHidden.current) return;
            (event.currentTarget as HTMLElement).focus();
          }}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            if (!visible) return;
            const active = document.activeElement;
            const focusMovedElsewhere = active && active !== document.body;
            if (!focusMovedElsewhere && previousFocus instanceof HTMLElement) {
              previousFocus.focus({ preventScroll: true });
            }
          }}
          onEscapeKeyDown={(event) => {
            // 组字时按 Escape 是取消候选词；WebKit 此时只有 keyCode 229 可供识别。
            if (!dismissible || event.isComposing || event.keyCode === 229) {
              event.preventDefault();
            }
          }}
          // 遮罩点击由外层处理；焦点移到命令面板或消息提示时不应关闭弹窗。
          onInteractOutside={(event) => event.preventDefault()}
        >
          <LayerPanel
            layered={visible}
            className={cn(
              "mx-auto flex max-h-[calc(100dvh-2rem)] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-solid border-border bg-card p-5 text-left text-foreground shadow-lg outline-none sm:p-6",
              panelClassName
            )}
          >
            <div className="flex shrink-0 items-start justify-between gap-4">
              <div>
                <DialogPrimitive.Title className="m-0 text-lg font-semibold text-foreground">
                  {title}
                </DialogPrimitive.Title>
                {description ? (
                  <DialogPrimitive.Description className="mb-0 mt-1 text-xs leading-5 text-muted-foreground">
                    {description}
                  </DialogPrimitive.Description>
                ) : null}
              </div>
              {dismissible ? (
                <Button
                  variant="ghost"
                  size="compact-icon"
                  aria-label={closeLabel}
                  onClick={onClose}
                >
                  <X />
                </Button>
              ) : null}
            </div>

            <div className="mt-5 min-h-0 flex-1 overflow-y-auto pr-1">
              {children}
            </div>

            {footer ? (
              <div className="mt-5 flex shrink-0 flex-wrap justify-end gap-2 border-0 border-t border-solid border-border pt-4 sm:flex-nowrap">
                {footer}
              </div>
            ) : null}
          </LayerPanel>
        </DialogPrimitive.Content>
      </div>
    </DialogPrimitive.Root>
  );
}
