import { createContext, useContext, useEffect, useEffectEvent } from 'react';
import { WorkspaceDialog, type WorkspaceDialogProps } from '@/components/ui/workspace-dialog';

/** 已打开弹窗的关闭函数，供 `ApiWorkspaceHandle.closeModals` 统一关闭，工作台隐藏时也有效。 */
export const ApiDialogContext = createContext<Set<() => void> | null>(null);

/** 接口工作台各面板使用的弹窗：共享弹窗，另外登记关闭函数。 */
export function ApiDialog(props: WorkspaceDialogProps) {
  const closers = useContext(ApiDialogContext);
  const onClose = useEffectEvent(props.onClose);

  useEffect(() => {
    if (!props.open || !closers) return;
    const close = () => onClose();
    closers.add(close);
    return () => {
      closers.delete(close);
    };
  }, [props.open, closers]);

  return <WorkspaceDialog {...props} />;
}
