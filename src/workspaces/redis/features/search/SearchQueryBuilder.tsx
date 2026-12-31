import { useState } from "react";
import type { SearchIndexAttribute } from "../../lib/types";
import { buildSearchQuery, queryBuilderFields, type SearchFilter } from "./queryBuilder";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { emptyTextClass, fieldsetClass, helpClass } from "../../components/classNames";

interface Props {
  attributes: SearchIndexAttribute[];
  disabled: boolean;
  onApply: (query: string) => void;
}

export function SearchQueryBuilder({ attributes, disabled, onApply }: Props) {
  const fields = queryBuilderFields(attributes);
  const newFilter = (): SearchFilter => ({ field: fields[0]?.name ?? "", type: fields[0]?.type ?? "TEXT", value: "", unit: "km" });
  const [filters, setFilters] = useState<SearchFilter[]>(() => fields.length ? [newFilter()] : []);
  const result = buildSearchQuery(filters);
  const update = (index: number, changes: Partial<SearchFilter>) => setFilters((current) => current.map((filter, position) => position === index ? { ...filter, ...changes } : filter));

  return <details className="my-3 [&>summary]:cursor-pointer [&>summary]:text-primary">
    <summary>可视查询构建器</summary>
    <p className={helpClass}>所有条件同时满足。文本按短语匹配，标签按完整值匹配；回填后点击“查询”执行。</p>
    {fields.length === 0 ? <p className={emptyTextClass}>当前索引没有可用于构建的字段。支持 TEXT、TAG、NUMERIC、GEO 和简单字段别名。</p> : <>
      <fieldset className={fieldsetClass} disabled={disabled}>
        <legend>查询条件</legend>
        {filters.map((filter, index) => <div className="my-2.5 flex flex-wrap items-end gap-2.5 [&>div]:flex-[1_1_130px]" key={index}>
          <FormField label={<>条件 {index + 1} 字段</>}>
            {(control) => (
              <OptionSelect {...control} aria-label={`条件 ${index + 1} 字段`} value={filter.field} onChange={(value) => {
                const field = fields.find((item) => item.name === value);
                if (field) setFilters((current) => current.map((item, position) => position === index ? { field: field.name, type: field.type, value: "", unit: "km" } : item));
              }} options={fields.map((field) => ({ value: field.name, label: `${field.name} · ${field.type}` }))}
              />
            )}
          </FormField>
          <FormField label={filter.type === "NUMERIC" ? "下限（可留空）" : filter.type === "GEO" ? "经度" : "值"}>{(control) => <Input {...control} size="compact" aria-label={`条件 ${index + 1} 值`} value={filter.value} onChange={(event) => update(index, { value: event.target.value })} />}</FormField>
          {filter.type === "NUMERIC" ? <FormField label="上限（可留空）">{(control) => <Input {...control} size="compact" aria-label={`条件 ${index + 1} 上限`} value={filter.upper ?? ""} onChange={(event) => update(index, { upper: event.target.value })} />}</FormField> : null}
          {filter.type === "GEO" ? <>
            <FormField label="纬度">{(control) => <Input {...control} size="compact" aria-label={`条件 ${index + 1} 纬度`} value={filter.latitude ?? ""} onChange={(event) => update(index, { latitude: event.target.value })} />}</FormField>
            <FormField label="半径">{(control) => <Input {...control} size="compact" aria-label={`条件 ${index + 1} 半径`} value={filter.radius ?? ""} onChange={(event) => update(index, { radius: event.target.value })} />}</FormField>
            <FormField label="单位">{(control) => <OptionSelect {...control} aria-label={`条件 ${index + 1} 单位`} value={filter.unit ?? "km"} onChange={(value) => update(index, { unit: value })} options={["m", "km", "mi", "ft"].map((unit) => ({ value: unit, label: unit }))} />}</FormField>
          </> : null}
          <Button variant="ghost" size="compact" aria-label={`删除条件 ${index + 1}`} onClick={() => setFilters((current) => current.filter((_, position) => position !== index))}>删除条件</Button>
        </div>)}
        <Button variant="outline" size="compact" disabled={filters.length >= 8} onClick={() => setFilters((current) => [...current, newFilter()])}>添加查询条件</Button>
      </fieldset>
      {result.error ? <p className={helpClass}>{result.error}</p> : <pre aria-label="查询预览" className="whitespace-pre-wrap [overflow-wrap:anywhere]">{result.query}</pre>}
      <Button variant="outline" size="compact" disabled={disabled || result.query === null} onClick={() => { if (result.query !== null) onApply(result.query); }}>回填查询语句</Button>
    </>}
  </details>;
}
