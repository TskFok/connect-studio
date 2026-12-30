import { useImperativeHandle, useRef, type Ref } from "react";
import { flushSync } from "react-dom";

/** 外壳的原生模态弹窗，由顶栏按钮打开，由全局快捷键处理 Escape。 */
export interface HostDialogHandle {
  isOpen: () => boolean;
  /** 关闭后焦点回到 opener：WebKit 点击按钮不会使其获得焦点，不能依赖浏览器恢复。 */
  open: (opener: HTMLElement) => void;
  close: () => void;
}

/**
 * 使用原生 dialog 而不是共享的 Dialog：它位于浏览器顶层并自行使背景不可操作，
 * 不会改动工作台节点的 aria-hidden、焦点或滚动状态。
 */
export function useHostDialog(ref: Ref<HostDialogHandle>, { reset, focus, canClose, onClosed }: {
  /** 每次打开前恢复初始内容。 */
  reset: () => void;
  /** 打开后聚焦首个控件。 */
  focus: () => void;
  canClose?: () => boolean;
  onClosed?: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const close = () => {
    if (canClose?.() ?? true) dialog.current?.close();
  };

  useImperativeHandle(ref, () => ({
    isOpen: () => dialog.current?.open ?? false,
    open(element) {
      if (!dialog.current || dialog.current.open) return;
      opener.current = element;
      // 先恢复初始内容再显示，否则要聚焦的控件可能还处于隐藏状态。
      flushSync(reset);
      dialog.current.showModal();
      focus();
    },
    close,
  }));

  return {
    close,
    dialogProps: {
      ref: dialog,
      onClose() {
        onClosed?.();
        opener.current?.focus();
      },
    },
  };
}
