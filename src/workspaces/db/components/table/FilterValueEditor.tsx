import { useId, useLayoutEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { cn } from "@/lib/utils";
import { readSafeInputValue } from "../../../../utils/safeInput";
import {
  TWO_VALUE_OPERATORS,
  type WhereFilterConfig,
} from "../../utils/whereFilterUtils";

interface FilterValueEditorProps {
  filter: WhereFilterConfig;
  onConfirm: (values: Pick<WhereFilterConfig, "value" | "value2">) => void;
  onClose: () => void;
}

/** 编辑一个筛选条件的值。由调用方按需挂载，关闭即丢弃草稿。 */
export function FilterValueEditor({
  filter,
  onConfirm,
  onClose,
}: FilterValueEditorProps) {
  const [draftValue, setDraftValue] = useState(filter.value);
  const [draftValue2, setDraftValue2] = useState(filter.value2 ?? "");
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const needsTwoValues = TWO_VALUE_OPERATORS.includes(filter.operator);

  useLayoutEffect(() => {
    const input = inputRef.current;
    input?.focus();
    input?.setSelectionRange(input.value.length, input.value.length);
  }, []);

  const confirmValue = () =>
    onConfirm(
      needsTwoValues
        ? { value: draftValue, value2: draftValue2 }
        : { value: draftValue }
    );

  return (
    <div
      onKeyDown={(event) => {
        if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return;
        event.preventDefault();
        if (
          event.nativeEvent.isComposing ||
          event.keyCode === 229 ||
          event.repeat
        ) {
          return;
        }
        confirmValue();
      }}
    >
      <WorkspaceDialog
        open
        title="编辑筛选值"
        description={`${filter.column || "未选择列"} ${filter.operator}`}
        panelClassName="max-w-[720px]"
        onClose={onClose}
        footer={
          <>
            <Button variant="outline" onClick={onClose}>
              取消
            </Button>
            <Button onClick={confirmValue}>确定</Button>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          <ValueField
            label={needsTwoValues ? "起始值" : "值"}
            inputRef={inputRef}
            className={needsTwoValues ? "h-24" : "h-48"}
            value={draftValue}
            onChange={setDraftValue}
          />
          {needsTwoValues ? (
            <ValueField
              label="结束值"
              className="h-24"
              value={draftValue2}
              onChange={setDraftValue2}
            />
          ) : null}
          <div className="text-xs text-muted-foreground">
            {filter.operator === "IN"
              ? "多个值请使用英文逗号分隔，例如：1, 2, 3。"
              : needsTwoValues
                ? "请输入起始值和结束值。"
                : "字符串类型列可留空，表示匹配空字符串。"}
          </div>
        </div>
      </WorkspaceDialog>
    </div>
  );
}

function ValueField({
  label,
  inputRef,
  className,
  value,
  onChange,
}: {
  label: string;
  inputRef?: React.Ref<HTMLTextAreaElement>;
  className: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const id = useId();
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex h-7 items-center justify-between">
        <label htmlFor={id} className="text-xs font-medium">
          {label}
        </label>
        {value ? (
          <Button
            variant="ghost"
            size="compact-sm"
            aria-label={`清空${label}`}
            onClick={() => onChange("")}
          >
            清空
          </Button>
        ) : null}
      </div>
      <Textarea
        id={id}
        ref={inputRef}
        className={cn("resize-y font-mono", className)}
        value={value}
        onChange={(event) => onChange(readSafeInputValue(event.target))}
      />
    </div>
  );
}
