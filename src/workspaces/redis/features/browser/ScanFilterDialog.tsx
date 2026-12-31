import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { helpClass } from "../../components/classNames";

interface ScanFilterDialogProps {
  pattern: string;
  keyType: string;
  separator: string;
  showSeparator: boolean;
  arraySupported: boolean;
  vectorSetSupported: boolean;
  loading: boolean;
  onPatternChange: (pattern: string) => void;
  onPatternKeyDown: (event: React.KeyboardEvent<HTMLInputElement>) => void;
  onKeyTypeChange: (keyType: string) => void;
  onSeparatorChange: (separator: string) => void;
  onClose: () => void;
}

export default function ScanFilterDialog({
  pattern, keyType, separator, showSeparator, arraySupported, vectorSetSupported,
  loading, onPatternChange, onPatternKeyDown, onKeyTypeChange, onSeparatorChange, onClose,
}: ScanFilterDialogProps) {
  return (
    <WorkspaceDialog open title="SCAN 筛选" closeLabel="关闭筛选" panelClassName="max-w-lg" onClose={onClose}>
        <FormField label="键过滤">
          {(control) => (
            <Input
            {...control}
            size="compact"
            autoFocus
            value={pattern}
            onChange={(event) => onPatternChange(event.target.value)}
            onKeyDown={onPatternKeyDown}
            aria-describedby="key-filter-hint"
            disabled={loading}
          />
          )}
        </FormField>
        <p id="key-filter-hint" className={helpClass}>
          支持 Redis glob 模式，输入后自动刷新，也可按 Enter 立即扫描。
        </p>
        <FormField label="类型过滤" className="mt-4">
          {(control) => (
            <OptionSelect {...control} aria-label="类型过滤" aria-describedby="key-type-filter-hint" value={keyType} disabled={loading} placeholder="全部类型" clearLabel="全部类型" onChange={onKeyTypeChange} options={[
                { value: "string", label: "String" },
                { value: "hash", label: "Hash" },
                { value: "list", label: "List" },
                { value: "set", label: "Set" },
                { value: "zset", label: "Sorted Set" },
                { value: "stream", label: "Stream" },
                { value: "json", label: "JSON" },
                ...(arraySupported ? [{ value: "array", label: "Array" }] : []),
                ...(vectorSetSupported ? [{ value: "vectorset", label: "Vector Set" }] : []),
              ]} />
          )}
        </FormField>
        <p id="key-type-filter-hint" className={helpClass}>
          默认只加载键名；类型筛选会重新扫描，需要 Redis 6.0 或更高版本。
        </p>
        {showSeparator ? (
          <FormField label="键树分隔符" className="mt-4">
            {(control) => (
              <Input {...control} size="compact" value={separator} maxLength={16} onChange={(event) => onSeparatorChange(event.target.value)} placeholder="留空显示完整键名" />
            )}
          </FormField>
        ) : null}
    </WorkspaceDialog>
  );
}
