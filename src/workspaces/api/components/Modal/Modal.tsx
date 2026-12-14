import { useEffect, useRef } from 'react';
import { topDialog, useEscapeToClose } from '../../hooks/useEscapeToClose';
import './Modal.css';

interface ModalProps {
  workspaceActive?: boolean;
  open: boolean;
  title: string;
  onClose: () => void;
  onConfirm?: (value: string) => void;
  confirmLabel?: string;
  cancelLabel?: string;
  defaultValue?: string;
  placeholder?: string;
  multiline?: boolean;
}

export function Modal({
  workspaceActive = true,
  open,
  title,
  onClose,
  onConfirm,
  confirmLabel = '确定',
  cancelLabel = '取消',
  defaultValue = '',
  placeholder,
  multiline = false,
}: ModalProps) {
  const inputRef = useRef<HTMLInputElement | HTMLTextAreaElement>(null);
  const setInputRef = (element: HTMLInputElement | HTMLTextAreaElement | null) => {
    inputRef.current = element;
  };

  const dialog = useEscapeToClose(open, onClose, workspaceActive);

  useEffect(() => {
    if (open && workspaceActive && topDialog() === dialog.current) {
      inputRef.current?.focus();
    }
  }, [open, workspaceActive, dialog]);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!workspaceActive || topDialog() !== dialog.current) return;
    const value = inputRef.current?.value.trim() ?? '';
    onConfirm?.(value);
    onClose();
  };

  if (!open) return null;

  return (
    <div className="modal-overlay api-modal-overlay" onClick={onClose}>
      <div ref={dialog} role="dialog" aria-modal="true" aria-label={title} className="modal-dialog" onClick={(e) => e.stopPropagation()}>
        <form onSubmit={handleSubmit}>
          <h3 className="modal-title">{title}</h3>
          {multiline ? (
            <textarea
              ref={setInputRef}
              className="modal-input"
              autoCapitalize="off"
              autoCorrect="off"
              defaultValue={defaultValue}
              placeholder={placeholder}
              rows={8}
            />
          ) : (
            <input
              ref={setInputRef}
              type="text"
              className="modal-input"
              autoCapitalize="off"
              autoCorrect="off"
              defaultValue={defaultValue}
              placeholder={placeholder}
            />
          )}
          <div className="modal-actions">
            <button type="button" className="modal-btn modal-btn-cancel" onClick={onClose}>
              {cancelLabel}
            </button>
            <button type="submit" className="modal-btn modal-btn-confirm">
              {confirmLabel}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
