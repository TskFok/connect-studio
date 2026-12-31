import type { ReactNode } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { cn } from '@/lib/utils';
import type { KeyValueField } from '../types';
import { rowDangerActionClass } from './classNames';

type EditableField = Pick<KeyValueField, 'key' | 'value' | 'description' | 'enabled'>;

interface KeyValueTableProps<Row extends EditableField> {
  rows: Row[];
  /** 换到另一组数据（如切换环境）时应改变，让输入框重新创建。 */
  scope?: string;
  keyPlaceholder?: string;
  valuePlaceholder?: string;
  descriptionLabel?: string;
  addLabel: string;
  /** 每次只带用户改动的那一个字段。 */
  onChange: (index: number, patch: Partial<EditableField>) => void;
  onRemove: (index: number) => void;
  onAdd: () => void;
  /** 键名输入框之后的内容。 */
  renderKeyExtra?: (row: Row, index: number) => ReactNode;
  /** 返回内容时替换值输入框。 */
  renderValue?: (row: Row, index: number) => ReactNode;
  /** 描述输入框之前的内容。 */
  renderDescriptionExtra?: (row: Row, index: number) => ReactNode;
}

const gridClass = 'grid grid-cols-[44px_minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_44px]';
const cellClass = 'flex min-w-0 items-center border-l border-border';
const inputClass =
  'h-full min-h-9 flex-1 rounded-none border-0 bg-transparent text-[13px] focus-visible:outline-offset-[-1px] focus-visible:ring-inset';

/** 请求参数、请求头、表单字段与共享变量共用的键值表格。 */
export function KeyValueTable<Row extends EditableField>({
  rows,
  scope = '',
  keyPlaceholder = 'key',
  valuePlaceholder = 'value',
  descriptionLabel = 'description',
  addLabel,
  onChange,
  onRemove,
  onAdd,
  renderKeyExtra,
  renderValue,
  renderDescriptionExtra,
}: KeyValueTableProps<Row>) {
  return (
    <>
      <div className="divide-x-0 divide-y divide-solid divide-border overflow-hidden rounded-md border border-border bg-surface">
        <div className={cn(gridClass, 'bg-surface-subtle text-[11px] font-semibold uppercase text-muted-foreground')}>
          <span />
          {['key', 'value', descriptionLabel].map((label) => (
            <span key={label} className="border-l border-border px-3 py-2">{label}</span>
          ))}
          <span className="border-l border-border" />
        </div>
        {rows.map((row, index) => (
          <div key={`${scope}${index}`} className={gridClass}>
            <label className="flex cursor-pointer items-center justify-center">
              <Checkbox
                aria-label={`启用第 ${index + 1} 行`}
                checked={row.enabled !== false}
                onChange={(e) => onChange(index, { enabled: e.target.checked })}
              />
            </label>
            <div className={cellClass}>
              <Input
                className={inputClass}
                placeholder={keyPlaceholder}
                value={row.key}
                onChange={(e) => onChange(index, { key: e.target.value })}
              />
              {renderKeyExtra?.(row, index)}
            </div>
            <div className={cellClass}>
              {renderValue?.(row, index) ?? (
                <Input
                  className={inputClass}
                  placeholder={valuePlaceholder}
                  value={row.value}
                  onChange={(e) => onChange(index, { value: e.target.value })}
                />
              )}
            </div>
            <div className={cellClass}>
              {renderDescriptionExtra?.(row, index)}
              <Input
                className={inputClass}
                placeholder="描述（不参与请求）"
                value={row.description}
                onChange={(e) => onChange(index, { description: e.target.value })}
              />
            </div>
            <div className="flex items-center justify-center border-l border-border">
              <button
                type="button"
                className={rowDangerActionClass}
                title="删除"
                aria-label={`删除第 ${index + 1} 行`}
                onClick={() => onRemove(index)}
              >
                <Trash2 />
              </button>
            </div>
          </div>
        ))}
      </div>
      <Button variant="outline" size="compact" className="mt-3" onClick={onAdd}>
        <Plus />
        {addLabel}
      </Button>
    </>
  );
}

/** 表格行内的二选一开关。每行都有一个，用原生按钮，不用较重的下拉组件。 */
export function RowToggle<Value extends string>({ label, value, options, onChange }: {
  label: string;
  value: Value;
  options: readonly { value: Value; label: string }[];
  onChange: (value: Value) => void;
}) {
  return (
    <div className="mx-2 inline-flex shrink-0 overflow-hidden rounded-sm border border-border" role="group" aria-label={label}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          aria-pressed={option.value === value}
          className={cn(
            'px-2 py-1 text-xs text-muted-foreground ui-focus hover:bg-surface-muted focus-visible:outline-offset-[-1px] focus-visible:ring-inset',
            option.value === value && 'bg-accent text-primary hover:bg-accent'
          )}
          onClick={() => onChange(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}
