import { createContext, useContext, useEffect, useRef } from 'react';

export const ApiDialogContext = createContext<{
  active: boolean;
  closers: Set<() => void>;
} | null>(null);

export function ignoreShortcut(event: KeyboardEvent) {
  return event.defaultPrevented || event.isComposing || event.keyCode === 229;
}

/** 原生模态框与宿主遮罩优先；同层 API 弹窗按 DOM 绘制顺序处理。 */
export function topDialog() {
  const host = document.querySelector('dialog[open], #globalBackupModal:not([hidden]), .mask.is-on');
  if (host) return host;
  const dialogs = document.querySelectorAll('[role="dialog"], [role="alertdialog"]');
  for (let i = dialogs.length - 1; i >= 0; i--) {
    const dialog = dialogs[i];
    if (dialog.closest('[hidden], [aria-hidden="true"], dialog:not([open]), .stage > .view:not(.is-on)')) continue;
    const style = getComputedStyle(dialog);
    if (style.display !== 'none' && style.visibility !== 'hidden') return dialog;
  }
  return null;
}

export function useEscapeToClose(open: boolean, onClose: () => void, workspaceActive = true) {
  const ref = useRef<HTMLDivElement>(null);
  const context = useContext(ApiDialogContext);
  const active = workspaceActive && (context?.active ?? true);
  const closers = context?.closers;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const close = () => onCloseRef.current();
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || ignoreShortcut(event) || topDialog() !== ref.current) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      close();
    };
    closers?.add(close);
    if (active) document.addEventListener('keydown', handleKeyDown);
    return () => {
      closers?.delete(close);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [open, active, closers]);

  return ref;
}
