import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { helpClass } from "../../components/classNames";

interface CommandInputProps {
  value: string;
  canExecute: boolean;
  loading: boolean;
  onChange: (value: string) => void;
  onSubmit: () => void;
  onKeyDown?: (event: React.KeyboardEvent<HTMLTextAreaElement>) => void;
  onCursorChange?: (position: number) => void;
  inputRef?: React.RefObject<HTMLTextAreaElement | null>;
}

export function CommandInput({
  value,
  canExecute,
  loading,
  onChange,
  onSubmit,
  onKeyDown,
  onCursorChange,
  inputRef,
}: CommandInputProps) {
  const handleSubmit = (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    onSubmit();
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) {
      return;
    }
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      onSubmit();
    }
  };

  return (
    <form className="mt-4 flex min-h-0 flex-auto flex-col" onSubmit={handleSubmit}>
      <FormField label="Redis 命令" className="min-h-0 flex-auto">
        {(control) => (
        <Textarea
          {...control}
          size="compact"
          className="min-h-[180px] flex-auto resize-none font-mono"
          data-primary-input="workbench"
          ref={inputRef}
          value={value}
          onChange={(event) => {
            onChange(event.target.value);
            onCursorChange?.(event.target.selectionStart);
          }}
          onSelect={(event) => onCursorChange?.(event.currentTarget.selectionStart)}
          onClick={(event) => onCursorChange?.(event.currentTarget.selectionStart)}
          onKeyUp={(event) => onCursorChange?.(event.currentTarget.selectionStart)}
          onKeyDown={handleKeyDown}
          aria-describedby="redis-command-helper"
          placeholder="例如：PING 或 GET app:session"
          rows={7}
          disabled={loading}
        />
        )}
      </FormField>
      <div className="mt-3 flex items-center justify-between gap-3">
        <p id="redis-command-helper" className={cn(helpClass, "m-0")}>
          使用 Cmd/Ctrl + Enter 执行；每行一条命令，# 或 // 开头为注释
        </p>
        <Button
          size="compact"
          type="submit"
          disabled={!canExecute || loading}
        >
          {loading ? "执行中…" : "执行"}
        </Button>
      </div>
    </form>
  );
}

export default CommandInput;
