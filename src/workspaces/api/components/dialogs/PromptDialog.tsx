import { useRef } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { ApiDialog } from './ApiDialog';

interface PromptDialogProps {
  open: boolean;
  title: string;
  onClose: () => void;
  /** 收到去除首尾空白后的内容，可能为空字符串。 */
  onConfirm: (value: string) => void;
  confirmLabel?: string;
  defaultValue?: string;
  placeholder?: string;
  /** 多行输入时 Enter 换行，只能用按钮确认。 */
  multiline?: boolean;
}

/** 只有一个输入框的弹窗。 */
export function PromptDialog({
  open,
  title,
  onClose,
  onConfirm,
  confirmLabel = '确定',
  defaultValue = '',
  placeholder,
  multiline = false,
}: PromptDialogProps) {
  const field = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);
  const setField = (element: HTMLInputElement | HTMLTextAreaElement | null) => {
    field.current = element;
  };
  const confirm = () => {
    onConfirm(field.current?.value.trim() ?? '');
    onClose();
  };

  return (
    <ApiDialog
      open={open}
      title={title}
      panelClassName={multiline ? 'max-w-lg' : 'max-w-sm'}
      onClose={onClose}
      onConfirm={confirm}
      footer={
        <>
          <Button variant="outline" onClick={onClose}>取消</Button>
          <Button onClick={confirm}>{confirmLabel}</Button>
        </>
      }
    >
      {multiline ? (
        <Textarea ref={setField} autoFocus defaultValue={defaultValue} placeholder={placeholder} rows={8} />
      ) : (
        <Input ref={setField} autoFocus defaultValue={defaultValue} placeholder={placeholder} />
      )}
    </ApiDialog>
  );
}
