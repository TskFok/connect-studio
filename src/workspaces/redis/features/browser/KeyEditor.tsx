import { useState } from "react";
import { byteIdentity, bytesFromInput, bytesToInput, bytesToSingleLineInput, bytesToMultilineInput, isBinary, type ByteFormat, type RedisBytes } from "../../lib/redisBytes";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";

import type { RedisValue } from "../../lib/types";
import {
  cloneRedisValue,
  redisValueKind,
  type RedisValueKind,
} from "./browserState";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { eyebrowClass, fieldsetClass, formActionsClass, panelHeadingClass, tagClass } from "../../components/classNames";

interface KeyEditorProps {
  value: RedisValue;
  showKeyActions?: boolean;
  ttlMs: number;
  busy: boolean;
  error: string | null;
  onSave: (value: RedisValue) => Promise<void>;
  onDelete: () => Promise<void>;
  onSetTtl: (ttlMs: number) => Promise<void>;
}

function mapValueBytes(value: RedisValue, convert: (value: RedisBytes, path: string) => RedisBytes): RedisValue {
  if ("String" in value) return { String: { value: convert(value.String.value, "string") } };
  if ("Hash" in value) return { Hash: { fields: value.Hash.fields.map((entry, index) => ({ field: convert(entry.field, `hash.${index}.field`), value: convert(entry.value, `hash.${index}.value`) })) } };
  if ("List" in value) return { List: { items: value.List.items.map((entry, index) => convert(entry, `list.${index}`)) } };
  if ("Set" in value) return { Set: { members: value.Set.members.map((entry, index) => convert(entry, `set.${index}`)) } };
  if ("SortedSet" in value) return { SortedSet: { members: value.SortedSet.members.map((entry, index) => ({ ...entry, member: convert(entry.member, `sorted-set.${index}`) })) } };
  return cloneRedisValue(value);
}

function prepareEditor(value: RedisValue) {
  const formats: Record<string, ByteFormat> = {};
  const draft = mapValueBytes(value, (bytes, path) => {
    const format = isBinary(bytes) ? "hex" : "utf8";
    formats[path] = format;
    return bytesToInput(bytes, format);
  });
  return { draft, formats };
}

// Basic byte fields in the editor draft contain the text of their selected encoding.
function draftText(value: RedisBytes): string {
  return typeof value === "string" ? value : bytesToInput(value, "hex");
}

function formatJson(value: unknown): string {
  return JSON.stringify(value, null, 2) ?? "null";
}

function editorTitle(kind: RedisValueKind): string {
  switch (kind) {
    case "string":
      return "String 值";
    case "hash":
      return "Hash 字段";
    case "list":
      return "List 元素";
    case "set":
      return "Set 成员";
    case "sorted-set":
      return "Sorted Set 成员";
    case "json":
      return "JSON 文档";
    case "stream":
      return "Stream 条目";
    case "array":
      return "Array 数据";
    case "vectorset":
      return "Vector Set 数据";
  }
}

export function KeyEditor({
  value,
  showKeyActions = true,
  ttlMs,
  busy,
  error,
  onSave,
  onDelete,
  onSetTtl,
}: KeyEditorProps) {
  const [initial] = useState(() => prepareEditor(value));
  const [draft, setDraft] = useState<RedisValue>(initial.draft);
  const [formats, setFormats] = useState(initial.formats);
  const [jsonDraft, setJsonDraft] = useState(() =>
    "Json" in value ? formatJson(value.Json.value) : "",
  );
  const [ttlDraft, setTtlDraft] = useState(() => (ttlMs >= 0 ? String(ttlMs) : ""));
  const [validationError, setValidationError, validationErrorToken] = useFeedbackState<string | null>(null);

  const kind = redisValueKind(draft);

  const encodingSelect = (path: string, label: string, text: RedisBytes, update: (text: string) => void, multiline = false) => <FormField label={<>{label}编码</>}>
    {(control) => (
      <OptionSelect {...control} aria-label={`${label}编码`} value={formats[path] ?? "utf8"} disabled={busy} onChange={(value) => {
        const nextFormat = value as ByteFormat;
        try {
          const encoded = (multiline ? bytesToMultilineInput : bytesToSingleLineInput)(bytesFromInput(draftText(text), formats[path] ?? "utf8"), nextFormat);
          update(encoded);
          setFormats((previous) => ({ ...previous, [path]: nextFormat }));
          setValidationError(null);
        } catch (caught) { setValidationError(caught instanceof Error ? caught.message : "数据编码无效。"); }
      }} options={[
          { value: "utf8", label: "UTF-8" },
          { value: "hex", label: "Hex" },
          { value: "base64", label: "Base64" },
        ]}
      />
    )}
  </FormField>;

  const updateString = (next: string) => {
    setDraft({ String: { value: next } });
    setValidationError(null);
  };

  const updateHashField = (index: number, field: "field" | "value", next: string) => {
    if (!("Hash" in draft)) {
      return;
    }
    const fields = draft.Hash.fields.map((entry, entryIndex) =>
      entryIndex === index ? { ...entry, [field]: next } : entry,
    );
    setDraft({ Hash: { fields } });
    setValidationError(null);
  };

  const updateListItem = (index: number, next: string) => {
    if (!("List" in draft)) {
      return;
    }
    const items = draft.List.items.map((item, itemIndex) =>
      itemIndex === index ? next : item,
    );
    setDraft({ List: { items } });
    setValidationError(null);
  };

  const updateSetMember = (index: number, next: string) => {
    if (!("Set" in draft)) {
      return;
    }
    const members = draft.Set.members.map((member, memberIndex) =>
      memberIndex === index ? next : member,
    );
    setDraft({ Set: { members } });
    setValidationError(null);
  };

  const updateSortedSetMember = (
    index: number,
    field: "member" | "score",
    next: string,
  ) => {
    if (!("SortedSet" in draft)) {
      return;
    }
    const members = draft.SortedSet.members.map((entry, entryIndex) => {
      if (entryIndex !== index) {
        return entry;
      }
      if (field === "member") {
        return { ...entry, member: next };
      }
      return { ...entry, score: next.trim() === "" ? Number.NaN : Number(next) };
    });
    setDraft({ SortedSet: { members } });
    setValidationError(null);
  };

  const updateStreamEntry = (
    entryIndex: number,
    fieldIndex: number,
    field: "field" | "value",
    next: string,
  ) => {
    if (!("Stream" in draft)) {
      return;
    }
    const entries = draft.Stream.entries.map((entry, currentEntryIndex) => {
      if (currentEntryIndex !== entryIndex) {
        return entry;
      }
      return {
        ...entry,
        fields: entry.fields.map((item, currentFieldIndex) =>
          currentFieldIndex === fieldIndex ? { ...item, [field]: next } : item,
        ),
      };
    });
    setDraft({ Stream: { entries } });
    setValidationError(null);
  };

  const updateStreamEntryId = (entryIndex: number, next: string) => {
    if (!("Stream" in draft)) {
      return;
    }
    setDraft({
      Stream: {
        entries: draft.Stream.entries.map((entry, currentEntryIndex) =>
          currentEntryIndex === entryIndex ? { ...entry, id: next } : entry,
        ),
      },
    });
    setValidationError(null);
  };

  const addRow = () => {
    if ("Hash" in draft) {
      setDraft({
        Hash: { fields: [...draft.Hash.fields, { field: "", value: "" }] },
      });
    } else if ("List" in draft) {
      setDraft({ List: { items: [...draft.List.items, ""] } });
    } else if ("Set" in draft) {
      setDraft({ Set: { members: [...draft.Set.members, ""] } });
    } else if ("SortedSet" in draft) {
      setDraft({
        SortedSet: {
          members: [...draft.SortedSet.members, { member: "", score: 0 }],
        },
      });
    } else if ("Stream" in draft) {
      setDraft({
        Stream: {
          entries: [
            ...draft.Stream.entries,
            { id: "*", fields: [{ field: "", value: "" }] },
          ],
        },
      });
    }
    setValidationError(null);
  };

  const removeRow = (index: number) => {
    setFormats((previous) => Object.fromEntries(Object.entries(previous).flatMap(([path, format]) => {
      const [prefix, row, ...tail] = path.split(".");
      if (prefix !== kind || row === undefined || Number(row) < index) return [[path, format]];
      if (Number(row) === index) return [];
      return [[[prefix, String(Number(row) - 1), ...tail].join("."), format]];
    })));

    if ("Hash" in draft) {
      setDraft({ Hash: { fields: draft.Hash.fields.filter((_, row) => row !== index) } });
    } else if ("List" in draft) {
      setDraft({ List: { items: draft.List.items.filter((_, row) => row !== index) } });
    } else if ("Set" in draft) {
      setDraft({ Set: { members: draft.Set.members.filter((_, row) => row !== index) } });
    } else if ("SortedSet" in draft) {
      setDraft({
        SortedSet: {
          members: draft.SortedSet.members.filter((_, row) => row !== index),
        },
      });
    } else if ("Stream" in draft) {
      setDraft({
        Stream: {
          entries: draft.Stream.entries.filter((_, row) => row !== index),
        },
      });
    }
    setValidationError(null);
  };

  const handleSave = async () => {
    let nextValue: RedisValue;
    try {
      nextValue = mapValueBytes(draft, (text, path) => bytesFromInput(draftText(text), formats[path] ?? "utf8"));
    } catch (caught) {
      setValidationError(caught instanceof Error ? caught.message : "数据编码无效。");
      return;
    }
    if ("Json" in nextValue) {
      try {
        nextValue = { Json: { value: JSON.parse(jsonDraft) } };
      } catch {
        setValidationError("JSON 格式无效。");
        return;
      }
    }
    if ("Set" in nextValue) {
      nextValue = {
        Set: { members: [...new Map(nextValue.Set.members.map((member) => [byteIdentity(member), member])).values()] },
      };
    }
    if (
      ("Hash" in nextValue && nextValue.Hash.fields.length === 0) ||
      ("List" in nextValue && nextValue.List.items.length === 0) ||
      ("Set" in nextValue && nextValue.Set.members.length === 0) ||
      ("SortedSet" in nextValue && nextValue.SortedSet.members.length === 0) ||
      ("Stream" in nextValue && nextValue.Stream.entries.length === 0)
    ) {
      setValidationError("至少保留一项，或使用“删除”操作删除键。");
      return;
    }
    if (
      "SortedSet" in nextValue &&
      nextValue.SortedSet.members.some((entry) => !Number.isFinite(entry.score))
    ) {
      setValidationError("分数必须是有限数字。");
      return;
    }
    if ("Stream" in nextValue) {
      const invalidStream = nextValue.Stream.entries.some((entry) => {
        const names = new Set(entry.fields.map((field) => field.field.trim()));
        return (
          entry.id.trim() === "" ||
          entry.fields.length === 0 ||
          entry.fields.some((field) => field.field.trim() === "") ||
          names.size !== entry.fields.length
        );
      });
      if (invalidStream) {
        setValidationError("Stream 字段名不能为空且不能重复。");
        return;
      }
    }

    setValidationError(null);
    await onSave(nextValue);
  };

  const handleTtl = async () => {
    const parsed = ttlDraft.trim() === "" ? Number.NaN : Number(ttlDraft);
    if (!Number.isInteger(parsed) || parsed < 0) {
      setValidationError("TTL 必须是大于等于 0 的整数毫秒。");
      return;
    }

    setValidationError(null);
    await onSetTtl(parsed);
  };

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        void handleSave();
      }}
      aria-busy={busy}
    >
      <div className={cn(panelHeadingClass, "items-center")}>
        <div>
          <p className={eyebrowClass}>编辑器</p>
          <h3>{editorTitle(kind)}</h3>
        </div>
        <span className={cn(tagClass, "uppercase")}>{kind === "sorted-set" ? "zset" : kind}</span>
      </div>

      {"String" in draft ? (
        <><FormField label="字符串值">
          {(control) => (
            <Textarea
              {...control}
              size="compact"
              value={draftText(draft.String.value)}
              onChange={(event) => updateString(event.target.value)}
              disabled={busy}
            />
          )}
        </FormField>
        {encodingSelect("string", "字符串值", draft.String.value, updateString, true)}</>
      ) : null}

      {"Hash" in draft ? (
        <fieldset className={fieldsetClass}>
          <legend>Hash 字段</legend>
          <div className="grid gap-2.5">
            {draft.Hash.fields.map((entry, index) => (
              <div className="grid items-end gap-2 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto]" key={`hash-${index}`}>
                <div className="grid min-w-0 gap-3">
                <FormField label={<>字段 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`字段 ${index + 1}`}
                      value={draftText(entry.field)}
                      onChange={(event) => updateHashField(index, "field", event.target.value)}
                      disabled={busy}
                    />
                  )}
                </FormField>
                {encodingSelect(`hash.${index}.field`, `字段 ${index + 1}`, entry.field, (next) => updateHashField(index, "field", next))}
                </div>
                <div className="grid min-w-0 gap-3">
                <FormField label={<>值 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`值 ${index + 1}`}
                      value={draftText(entry.value)}
                      onChange={(event) => updateHashField(index, "value", event.target.value)}
                      disabled={busy}
                    />
                  )}
                </FormField>
                {encodingSelect(`hash.${index}.value`, `值 ${index + 1}`, entry.value, (next) => updateHashField(index, "value", next))}
                </div>
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => removeRow(index)}
                  disabled={busy}
                  aria-label={`删除字段 ${index + 1}`}
                >
                  移除
                </Button>
              </div>
            ))}
          </div>
          <Button variant="outline" size="compact" onClick={addRow} disabled={busy}>
            添加字段
          </Button>
        </fieldset>
      ) : null}

      {"List" in draft ? (
        <fieldset className={fieldsetClass}>
          <legend>List 元素</legend>
          <div className="grid gap-2.5">
            {draft.List.items.map((item, index) => (
              <div className="grid items-end gap-2 grid-cols-[minmax(0,1fr)_auto]" key={`list-${index}`}>
                <div className="grid min-w-0 gap-3">
                <FormField label={<>元素 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`元素 ${index + 1}`}
                      value={draftText(item)}
                      onChange={(event) => updateListItem(index, event.target.value)}
                      disabled={busy}
                    />
                  )}
                </FormField>
                {encodingSelect(`list.${index}`, `元素 ${index + 1}`, item, (next) => updateListItem(index, next))}
                </div>
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => removeRow(index)}
                  disabled={busy}
                  aria-label={`删除元素 ${index + 1}`}
                >
                  移除
                </Button>
              </div>
            ))}
          </div>
          <Button variant="outline" size="compact" onClick={addRow} disabled={busy}>
            添加元素
          </Button>
        </fieldset>
      ) : null}

      {"Set" in draft ? (
        <fieldset className={fieldsetClass}>
          <legend>Set 成员</legend>
          <div className="grid gap-2.5">
            {draft.Set.members.map((member, index) => (
              <div className="grid items-end gap-2 grid-cols-[minmax(0,1fr)_auto]" key={`set-${index}`}>
                <div className="grid min-w-0 gap-3">
                <FormField label={<>成员 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`成员 ${index + 1}`}
                      value={draftText(member)}
                      onChange={(event) => updateSetMember(index, event.target.value)}
                      disabled={busy}
                    />
                  )}
                </FormField>
                {encodingSelect(`set.${index}`, `成员 ${index + 1}`, member, (next) => updateSetMember(index, next))}
                </div>
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => removeRow(index)}
                  disabled={busy}
                  aria-label={`删除成员 ${index + 1}`}
                >
                  移除
                </Button>
              </div>
            ))}
          </div>
          <Button
            variant="outline"
            size="compact"
            onClick={addRow}
            disabled={busy}
          >
            添加成员
          </Button>
        </fieldset>
      ) : null}

      {"SortedSet" in draft ? (
        <fieldset className={fieldsetClass}>
          <legend>Sorted Set 成员</legend>
          <div className="grid gap-2.5">
            {draft.SortedSet.members.map((entry, index) => (
              <div className="grid items-end gap-2 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto]" key={`zset-${index}`}>
                <div className="grid min-w-0 gap-3">
                <FormField label={<>成员 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`成员 ${index + 1}`}
                      value={draftText(entry.member)}
                      onChange={(event) =>
                        updateSortedSetMember(index, "member", event.target.value)
                      }
                      disabled={busy}
                    />
                  )}
                </FormField>
                {encodingSelect(`sorted-set.${index}`, `成员 ${index + 1}`, entry.member, (next) => updateSortedSetMember(index, "member", next))}
                </div>
                <FormField label={<>分数 {index + 1}</>}>
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      inputMode="decimal"
                      aria-label={`分数 ${index + 1}`}
                      value={Number.isNaN(entry.score) ? "" : String(entry.score)}
                      onChange={(event) =>
                        updateSortedSetMember(index, "score", event.target.value)
                      }
                      disabled={busy}
                    />
                  )}
                </FormField>
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => removeRow(index)}
                  disabled={busy}
                  aria-label={`删除成员 ${index + 1}`}
                >
                  移除
                </Button>
              </div>
            ))}
          </div>
          <Button
            variant="outline"
            size="compact"
            onClick={addRow}
            disabled={busy}
          >
            添加成员
          </Button>
        </fieldset>
      ) : null}

      {"Json" in draft ? (
        <FormField label="JSON 文档">
          {(control) => (
            <Textarea
              {...control}
              size="compact"
              className="min-h-[132px] font-mono"
              aria-label="JSON 文档"
              value={jsonDraft}
              onChange={(event) => {
                setJsonDraft(event.target.value);
                setValidationError(null);
              }}
              disabled={busy}
            />
          )}
        </FormField>
      ) : null}

      {"Stream" in draft ? (
        <fieldset className={fieldsetClass}>
          <legend>Stream 条目</legend>
          <div className="grid gap-2.5">
            {draft.Stream.entries.map((entry, entryIndex) => (
              <fieldset className="m-0 grid gap-2.5 rounded-sm border border-border p-3 [&>legend]:px-1.5 [&>legend]:text-[11px] [&>legend]:text-muted-foreground" key={`stream-${entryIndex}`}>
                <legend>条目 {entryIndex + 1}</legend>
                <FormField label="ID">
                  {(control) => (
                    <Input
                      {...control}
                      size="compact"
                      aria-label={`Stream 条目 ${entryIndex + 1} ID`}
                      value={entry.id}
                      onChange={(event) => updateStreamEntryId(entryIndex, event.target.value)}
                      disabled={busy}
                    />
                  )}
                </FormField>
                {entry.fields.map((field, fieldIndex) => (
                  <div className="grid items-end gap-2 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto]" key={`stream-${entryIndex}-${fieldIndex}`}>
                    <FormField label={<>字段 {fieldIndex + 1} 名称</>}>
                      {(control) => (
                        <Input
                          {...control}
                          size="compact"
                          aria-label={`Stream 字段 ${fieldIndex + 1} 名称`}
                          value={field.field}
                          onChange={(event) => updateStreamEntry(entryIndex, fieldIndex, "field", event.target.value)}
                          disabled={busy}
                        />
                      )}
                    </FormField>
                    <FormField label={<>字段 {fieldIndex + 1} 值</>}>
                      {(control) => (
                        <Input
                          {...control}
                          size="compact"
                          aria-label={`Stream 字段 ${fieldIndex + 1} 值`}
                          value={field.value}
                          onChange={(event) => updateStreamEntry(entryIndex, fieldIndex, "value", event.target.value)}
                          disabled={busy}
                        />
                      )}
                    </FormField>
                    <Button
                      variant="ghost"
                      size="compact"
                      onClick={() => {
                        if (!("Stream" in draft)) return;
                        setDraft({
                          Stream: {
                            entries: draft.Stream.entries.map((currentEntry, currentEntryIndex) =>
                              currentEntryIndex === entryIndex
                                ? {
                                    ...currentEntry,
                                    fields: currentEntry.fields.filter((_, currentFieldIndex) => currentFieldIndex !== fieldIndex),
                                  }
                                : currentEntry,
                            ),
                          },
                        });
                        setValidationError(null);
                      }}
                      disabled={busy}
                      aria-label={`移除 Stream 字段 ${fieldIndex + 1}`}
                    >
                      移除
                    </Button>
                  </div>
                ))}
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => {
                    if (!("Stream" in draft)) return;
                    setDraft({
                      Stream: {
                        entries: draft.Stream.entries.map((currentEntry, currentEntryIndex) =>
                          currentEntryIndex === entryIndex
                            ? { ...currentEntry, fields: [...currentEntry.fields, { field: "", value: "" }] }
                            : currentEntry,
                        ),
                      },
                    });
                    setValidationError(null);
                  }}
                  disabled={busy}
                >
                  添加字段
                </Button>
                <Button
                  variant="ghost"
                  size="compact"
                  onClick={() => removeRow(entryIndex)}
                  disabled={busy}
                  aria-label={`移除 Stream 条目 ${entryIndex + 1}`}
                >
                  移除条目
                </Button>
              </fieldset>
            ))}
          </div>
          <Button variant="outline" size="compact" onClick={addRow} disabled={busy}>
            添加 Stream 条目
          </Button>
        </fieldset>
      ) : null}

      {showKeyActions ? <div className="grid grid-cols-[minmax(0,1fr)_auto] items-end gap-2.5">
        <FormField label="TTL（毫秒）">
          {(control) => (
            <Input
              {...control}
              size="compact"
              type="number"
              min="0"
              step="1"
              inputMode="numeric"
              value={ttlDraft}
              onChange={(event) => {
                setTtlDraft(event.target.value);
                setValidationError(null);
              }}
              placeholder={ttlMs < 0 ? "当前为永久" : undefined}
              disabled={busy}
            />
          )}
        </FormField>
        <Button
          variant="outline"
          size="compact"
          onClick={() => void handleTtl()}
          disabled={busy}
        >
          设置 TTL
        </Button>
      </div> : null}

      {validationError || error ? <Toast
        kind="error"
        message={validationError ?? error ?? ""}
        onClose={validationError ? () => setValidationError(null) : undefined}
        resetKey={validationError ? validationErrorToken : error}
      /> : null}

      <div className={cn(formActionsClass, "justify-end")}>
        {showKeyActions ? <Button
          variant="destructive-outline"
          size="compact"
          onClick={() => void onDelete()}
          disabled={busy}
        >
          {busy ? "处理中…" : "删除"}
        </Button> : null}
        <Button size="compact" type="submit" disabled={busy}>
          {busy ? "保存中…" : "保存"}
        </Button>
      </div>
    </form>
  );
}

export default KeyEditor;
