import { useRef } from 'react';
import { Plus, X } from 'lucide-react';
import { Button } from '@/components/ui/button';
import type { BodyFormFile } from '../../types';
import { ApiDialog } from './ApiDialog';

interface FileSelectDialogProps {
  onClose: () => void;
  files: BodyFormFile[];
  onFilesChange: (update: (files: BodyFormFile[]) => BodyFormFile[]) => void;
  onSelectFromLocal: () => Promise<void>;
}

export function FileSelectDialog({ onClose, files, onFilesChange, onSelectFromLocal }: FileSelectDialogProps) {
  const localButton = useRef<HTMLButtonElement>(null);

  return (
    <ApiDialog open title="选择文件" closeLabel="关闭" panelClassName="max-w-md" onClose={onClose}>
      <div className="flex flex-col gap-3">
        <div className="flex min-h-11 items-start gap-2 rounded-md border border-border bg-surface-subtle p-2">
          {files.length > 0 ? (
            <>
              <div className="flex min-w-0 flex-1 flex-wrap gap-1.5">
                {files.map((file, index) => (
                  <span
                    key={index}
                    className="inline-flex max-w-full items-center gap-1 rounded-sm bg-accent py-0.5 pl-2 pr-0.5 text-xs"
                  >
                    <span className="truncate" title={file.path}>{file.name}</span>
                    <Button
                      variant="ghost"
                      size="compact-icon"
                      className="h-5 w-5 [&_svg]:size-3"
                      aria-label={`删除 ${file.name}`}
                      onClick={() => {
                        onFilesChange((current) => current.filter((item) => item.path !== file.path));
                        localButton.current?.focus();
                      }}
                    >
                      <X />
                    </Button>
                  </span>
                ))}
              </div>
              <Button
                variant="ghost"
                size="compact-icon"
                className="h-6 w-6 [&_svg]:size-3.5"
                aria-label="清除全部"
                title="清除全部"
                onClick={() => {
                  onFilesChange(() => []);
                  localButton.current?.focus();
                }}
              >
                <X />
              </Button>
            </>
          ) : (
            <span className="self-center px-1 text-xs text-muted-foreground">未选择文件</span>
          )}
        </div>
        <Button
          ref={localButton}
          variant="outline"
          className="w-full"
          autoFocus
          onClick={() => void onSelectFromLocal()}
        >
          <Plus />
          从本机选择文件
        </Button>
      </div>
    </ApiDialog>
  );
}
