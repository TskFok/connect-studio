import { useEffect, useRef } from 'react';
import { topDialog, useEscapeToClose } from '../../hooks/useEscapeToClose';
import type { BodyFormFile } from '../../types';
import { FastTooltip } from '../FastTooltip/FastTooltip';
import './FileSelectModal.css';

interface FileSelectModalProps {
  workspaceActive?: boolean;
  open: boolean;
  onClose: () => void;
  files: BodyFormFile[];
  onFilesChange: (update: (files: BodyFormFile[]) => BodyFormFile[]) => void;
  onSelectFromLocal: () => Promise<void>;
}

export function FileSelectModal({
  workspaceActive = true,
  open,
  onClose,
  files,
  onFilesChange,
  onSelectFromLocal,
}: FileSelectModalProps) {
  const dialog = useEscapeToClose(open, onClose, workspaceActive);
  const localButton = useRef<HTMLButtonElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (open && workspaceActive && topDialog() === dialog.current) {
      localButton.current?.focus();
    }
  }, [open, workspaceActive, dialog]);

  if (!open) return null;

  return (
    <div className="file-select-overlay" onClick={onClose}>
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="选择文件"
        className="file-select-modal"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key !== 'Tab') return;
          const [first, last] = [closeButton.current, localButton.current];
          if (e.target === (e.shiftKey ? first : last)) {
            e.preventDefault();
            (e.shiftKey ? last : first)?.focus();
          }
        }}
      >
        <div className="file-select-header">
          <span className="file-select-title">选择文件</span>
          <button
            ref={closeButton}
            type="button"
            className="file-select-close"
            onClick={onClose}
            aria-label="关闭"
          >
            ×
          </button>
        </div>
        <div className="file-select-body">
          <div className="file-select-input-wrap">
            {files.length > 0 ? (
              <div className="file-select-chips">
                {files.map((file, fi) => (
                  <span key={fi} className="file-select-chip">
                    <FastTooltip label={file.path}>
                      <span className="file-select-chip-name">{file.name}</span>
                    </FastTooltip>
                    <button
                      type="button"
                      className="file-select-chip-remove"
                      aria-label={`删除 ${file.name}`}
                      onClick={() => {
                        onFilesChange(current => current.filter(item => item.path !== file.path));
                        localButton.current?.focus();
                      }}
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            ) : (
              <span className="file-select-placeholder">未选择文件</span>
            )}
            {files.length > 0 && (
              <FastTooltip label="清除全部">
                <button
                  type="button"
                  className="file-select-clear"
                  aria-label="清除全部"
                  onClick={() => {
                    onFilesChange(() => []);
                    localButton.current?.focus();
                  }}
                >
                  ×
                </button>
              </FastTooltip>
            )}
          </div>
          <button
            ref={localButton}
            type="button"
            className="file-select-local-btn"
            onClick={onSelectFromLocal}
          >
            <span className="file-select-plus" aria-hidden>+</span>
            从本机选择文件
          </button>
        </div>
      </div>
    </div>
  );
}
