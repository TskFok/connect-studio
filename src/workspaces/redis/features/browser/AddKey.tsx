import { byteIdentity, bytesFromInput, bytesToSingleLineInput, bytesToMultilineInput, keyFromBytes, type ByteFormat } from "../../lib/redisBytes";
import Select from "../../components/Select";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useRedisWorkspaceContext } from "../../workspaceContext";

import { createArray, createKey, createVectorSet } from "../../lib/tauri";
import type {
  CreateArrayInput,
  CreateKeyInput,
  CreateVectorSetInput,
  KeyValue,
  RedisValue,
  StreamEntry,
  VectorSetElementPayload,
} from "../../lib/types";
import { browserErrorMessage } from "./browserState";

type CreateValueKind =
  | "string"
  | "hash"
  | "list"
  | "set"
  | "zset"
  | "json"
  | "stream"
  | "array"
  | "vectorset";

interface AddKeyProps {
  connectionId: string;
  busy: boolean;
  arraySupported?: boolean;
  vectorSetSupported?: boolean;
  onCreated: (detail: KeyValue) => void;
  onCancel: () => void;
}

function parseArrayCreate(
  mode: "contiguous" | "sparse",
  startIndex: string,
  valuesText: string,
): Pick<CreateArrayInput, "mode" | "start_index" | "values" | "elements" | "ttl_ms"> {
  const lines = parseNonEmptyLines(valuesText);
  if (lines.length === 0) {
    throw new Error("Array 至少需要一个值或稀疏元素。");
  }
  if (mode === "contiguous") {
    if (startIndex.trim() !== "" && !/^\d{1,20}$/.test(startIndex.trim())) {
      throw new Error("Array 起始索引必须是 0 到 20 位的非负整数。");
    }
    return {
      mode,
      start_index: startIndex.trim() || null,
      values: lines,
      elements: [],
      ttl_ms: null,
    };
  }

  const elements = lines.map((line) => {
    const separator = line.indexOf("=");
    const index = line.slice(0, separator).trim();
    if (separator <= 0 || !/^\d{1,20}$/.test(index)) {
      throw new Error("稀疏 Array 每行必须使用 index=value 格式。");
    }
    return { index, value: line.slice(separator + 1) };
  });
  if (new Set(elements.map((element) => element.index)).size !== elements.length) {
    throw new Error("Array 索引不能重复。");
  }
  return {
    mode,
    start_index: null,
    values: [],
    elements,
    ttl_ms: null,
  };
}

function parseVectorElements(text: string): VectorSetElementPayload[] {
  const lines = parseNonEmptyLines(text);
  if (lines.length === 0) {
    throw new Error("Vector Set 至少需要一个元素。");
  }
  const names = new Set<string>();
  return lines.map((line) => {
    const separator = line.indexOf("|");
    const name = line.slice(0, separator).trim();
    if (separator <= 0 || name === "" || names.has(name)) {
      throw new Error("Vector Set 每行必须使用 name|[向量] 格式，名称不能重复。");
    }
    names.add(name);
    let values: unknown;
    try {
      values = JSON.parse(line.slice(separator + 1));
    } catch {
      throw new Error("Vector Set 向量必须是 JSON 数组。");
    }
    if (
      !Array.isArray(values) ||
      values.length === 0 ||
      values.some((value) => typeof value !== "number" || !Number.isFinite(value))
    ) {
      throw new Error("Vector Set 向量必须是只包含有限数字的 JSON 数组。");
    }
    return {
      name,
      vector_values: values,
      vector_fp32_base64: null,
      attributes: null,
    };
  });
}

function parseNonEmptyLines(text: string): string[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

function parseValue(
  kind: CreateValueKind,
  stringValue: string,
  collectionText: string,
  jsonText: string,
  streamText: string,
  stringFormat: ByteFormat = "utf8",
  collectionFormat: ByteFormat = "utf8",
): RedisValue {
  if (kind === "string") {
    return { String: { value: bytesFromInput(stringValue, stringFormat) } };
  }
  if (kind === "json") {
    return { Json: { value: JSON.parse(jsonText) } };
  }
  if (kind === "stream") {
    const entries = JSON.parse(streamText) as StreamEntry[];
    if (
      !Array.isArray(entries) ||
      entries.length === 0 ||
      entries.some(
        (entry) =>
          typeof entry?.id !== "string" ||
          !Array.isArray(entry.fields) ||
          entry.fields.length === 0 ||
          entry.fields.some(
            (field) =>
              typeof field?.field !== "string" ||
              field.field.trim() === "" ||
              typeof field.value !== "string",
          ),
      )
    ) {
      throw new Error("Stream 至少需要一条包含字段和值的记录。");
    }
    return { Stream: { entries } };
  }

  if (collectionFormat !== "utf8") {
    let rows: unknown;
    try { rows = JSON.parse(collectionText); } catch { throw new Error("Hex/Base64 集合值必须是 JSON 数组。"); }
    if (!Array.isArray(rows) || rows.length === 0) throw new Error("集合至少需要一项数据。");
    const parse = (text: unknown) => {
      if (typeof text !== "string") throw new Error("编码字段必须是字符串。");
      return bytesFromInput(text, collectionFormat);
    };
    if (kind === "list") return { List: { items: rows.map(parse) } };
    if (kind === "set") return { Set: { members: [...new Map(rows.map((row) => { const bytes = parse(row); return [byteIdentity(bytes), bytes]; })).values()] } };
    if (kind === "hash") {
      const fields = rows.map((row) => ({ field: parse(row?.field), value: parse(row?.value) }));
      if (new Set(fields.map(({ field }) => byteIdentity(field))).size !== fields.length) throw new Error("Hash 字段名不能重复。");
      return { Hash: { fields } };
    }
    const members = rows.map((row) => {
      if (typeof row?.score !== "number" || !Number.isFinite(row.score)) throw new Error("Sorted Set 分数必须是有限数字。");
      return { member: parse(row.member), score: row.score };
    });
    return { SortedSet: { members } };
  }

  const lines = parseNonEmptyLines(collectionText);
  if (lines.length === 0) {
    throw new Error("至少填写一项数据。");
  }
  if (kind === "list") {
    return { List: { items: lines } };
  }
  if (kind === "set") {
    return { Set: { members: [...new Set(lines)] } };
  }
  if (kind === "hash") {
    const fields = lines.map((line) => {
      const separator = line.indexOf("=");
      if (separator <= 0) {
        throw new Error("Hash 每行必须使用 field=value 格式。");
      }
      return { field: line.slice(0, separator).trim(), value: line.slice(separator + 1) };
    });
    if (
      fields.some((field) => field.field === "") ||
      new Set(fields.map((field) => field.field)).size !== fields.length
    ) {
      throw new Error("Hash 字段名不能为空且不能重复。");
    }
    return { Hash: { fields } };
  }

  const members = lines.map((line) => {
    const separator = line.lastIndexOf("=");
    const member = line.slice(0, separator).trim();
    const score = Number(line.slice(separator + 1));
    if (separator <= 0 || member === "" || !Number.isFinite(score)) {
      throw new Error("Sorted Set 每行必须使用 member=数字格式。");
    }
    return { member, score };
  });
  return { SortedSet: { members } };
}

export function AddKey({
  connectionId,
  busy,
  arraySupported = false,
  vectorSetSupported = false,
  onCreated,
  onCancel,
}: AddKeyProps) {
  const { theme } = useRedisWorkspaceContext();
  const titleId = useId();
  const dialogRef = useRef<HTMLFormElement>(null);
  const keyInputRef = useRef<HTMLInputElement>(null);
  const [key, setKey] = useState("");
  const [keyFormat, setKeyFormat] = useState<ByteFormat>("utf8");
  const [stringFormat, setStringFormat] = useState<ByteFormat>("utf8");
  const [collectionFormat, setCollectionFormat] = useState<ByteFormat>("utf8");
  const [kind, setKind] = useState<CreateValueKind>("string");
  const [stringValue, setStringValue] = useState("");
  const [collectionText, setCollectionText] = useState("");
  const [jsonText, setJsonText] = useState('{"value":""}');
  const [streamText, setStreamText] = useState(
    '[{"id":"*","fields":[{"field":"event","value":""}]}]',
  );
  const [arrayMode, setArrayMode] = useState<"contiguous" | "sparse">("contiguous");
  const [arrayStartIndex, setArrayStartIndex] = useState("0");
  const [vectorDimension, setVectorDimension] = useState("");
  const [vectorQuantization, setVectorQuantization] = useState("");
  const [vectorText, setVectorText] = useState("");
  const [ttlText, setTtlText] = useState("");
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const isBusy = busy || submitting;
  const dialogStateRef = useRef({ isBusy, onCancel });
  dialogStateRef.current = { isBusy, onCancel };
  const mountedRef = useRef(false);
  const connectionRef = useRef(connectionId);
  connectionRef.current = connectionId;

  useLayoutEffect(() => {
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (keyInputRef.current && !keyInputRef.current.disabled) {
      keyInputRef.current.focus({ preventScroll: true });
    } else {
      dialogRef.current?.focus({ preventScroll: true });
    }

    // Let Select handle Escape first when its popup is open.
    const keydown = (event: KeyboardEvent) => {
      event.stopPropagation();
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (event.key === "Escape") {
        event.preventDefault();
        if (!dialogStateRef.current.isBusy) dialogStateRef.current.onCancel();
      } else if (event.key === "Tab") {
        const focusable = Array.from(dialogRef.current?.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled)',
        ) ?? []);
        const currentIndex = focusable.indexOf(document.activeElement as HTMLElement);
        const nextIndex = currentIndex < 0
          ? event.shiftKey ? focusable.length - 1 : 0
          : (currentIndex + (event.shiftKey ? -1 : 1) + focusable.length) % focusable.length;
        event.preventDefault();
        (focusable[nextIndex] ?? dialogRef.current)?.focus({ preventScroll: true });
      }
    };
    document.addEventListener("keydown", keydown);
    return () => {
      document.removeEventListener("keydown", keydown);
      if (previousFocus?.isConnected) previousFocus.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const handleFillExample = () => {
    if (isBusy) return;
    if (key.trim() === "") { setKey(`example:${kind}:${crypto.randomUUID()}`); setKeyFormat("utf8"); }
    setStringFormat("utf8"); setCollectionFormat("utf8");
    setError(null);

    switch (kind) {
      case "string":
        setStringValue("Hello, Redis!");
        break;
      case "hash":
        setCollectionText("name=Alice\nage=28\ncity=Shanghai");
        break;
      case "list":
        setCollectionText("创建项目\n编写代码\n运行测试");
        break;
      case "set":
        setCollectionText("Redis\nTypeScript\nReact");
        break;
      case "zset":
        setCollectionText("Alice=100\nBob=85\nCharlie=72.5");
        break;
      case "json":
        setJsonText(JSON.stringify({ name: "Alice", age: 28, active: true, tags: ["redis", "demo"] }, null, 2));
        break;
      case "stream":
        setStreamText(JSON.stringify([{
          id: "*",
          fields: [
            { field: "event", value: "user.created" },
            { field: "user_id", value: "1001" },
          ],
        }], null, 2));
        break;
      case "array":
        setArrayStartIndex("0");
        setCollectionText(arrayMode === "sparse" ? "0=apple\n5=banana\n10=cherry" : "apple\nbanana\ncherry");
        break;
      case "vectorset":
        setVectorDimension("3");
        setVectorQuantization("f32");
        setVectorText("apple|[0.1,0.2,0.3]\nbanana|[0.4,0.5,0.6]\ncherry|[0.7,0.8,0.9]");
        break;
    }
  };

  const changeFormat = (text: string, format: ByteFormat, next: ByteFormat, setText: (value: string) => void, setFormat: (value: ByteFormat) => void, singleLine = false) => {
    try { setText((singleLine ? bytesToSingleLineInput : bytesToMultilineInput)(bytesFromInput(text, format), next)); setFormat(next); setError(null); }
    catch (caught) { setError(caught instanceof Error ? caught.message : "数据编码无效。"); }
  };
  const formatSelect = (label: string, format: ByteFormat, change: (format: ByteFormat) => void) => <label className="field"><span>{label}</span><Select aria-label={label} value={format} disabled={isBusy} onChange={(event) => change(event.target.value as ByteFormat)}><option value="utf8">UTF-8</option><option value="hex">Hex</option><option value="base64">Base64</option></Select></label>;
  const changeCollectionFormat = (next: ByteFormat) => {
    try {
      if (collectionText === "") { setCollectionFormat(next); setError(null); return; }
      const parsed = parseValue(kind, stringValue, collectionText, jsonText, streamText, stringFormat, collectionFormat);
      let rows: unknown[] = [];
      if ("Hash" in parsed) rows = parsed.Hash.fields.map(({ field, value }) => ({ field: bytesToMultilineInput(field, next), value: bytesToMultilineInput(value, next) }));
      else if ("SortedSet" in parsed) rows = parsed.SortedSet.members.map(({ member, score }) => ({ member: bytesToMultilineInput(member, next), score }));
      else if ("List" in parsed) rows = parsed.List.items.map((item) => bytesToMultilineInput(item, next));
      else if ("Set" in parsed) rows = parsed.Set.members.map((item) => bytesToMultilineInput(item, next));
      if (next === "utf8") {
        // The line format cannot represent embedded newlines or empty entries losslessly.
        const text = rows.map((row) => typeof row === "string" ? row : "field" in (row as object) ? `${(row as { field: string }).field}=${(row as { value: string }).value}` : `${(row as { member: string }).member}=${(row as { score: number }).score}`).join("\n");
        const reparsed = parseValue(kind, "", text, "", "");
        if (JSON.stringify(reparsed) !== JSON.stringify(parsed)) throw new Error("这些字节无法无损转换为按行 UTF-8 输入，请继续使用 Hex 或 Base64。");
        setCollectionText(text);
      } else setCollectionText(JSON.stringify(rows, null, 2));
      setCollectionFormat(next); setError(null);
    } catch (caught) { setError(caught instanceof Error ? caught.message : "集合编码无效。"); }
  };

  const handleSubmit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (isBusy) return;
    let normalizedKey: string;
    try { normalizedKey = keyFromBytes(bytesFromInput(key, keyFormat)); }
    catch (caught) { setError(caught instanceof Error ? caught.message : "键名编码无效。"); return; }

    const ttlTextValue = ttlText.trim();
    const ttlMs = ttlTextValue === "" ? null : Number(ttlTextValue);
    if (ttlMs !== null && (!Number.isInteger(ttlMs) || ttlMs < 0)) {
      setError("TTL 必须是大于等于 0 的整数毫秒。");
      return;
    }

    let value: RedisValue | null = null;
    let arrayInput: Pick<
      CreateArrayInput,
      "mode" | "start_index" | "values" | "elements" | "ttl_ms"
    > | null = null;
    let vectorInput: VectorSetElementPayload[] | null = null;
    try {
      if (kind === "array") {
        arrayInput = parseArrayCreate(arrayMode, arrayStartIndex, collectionText);
      } else if (kind === "vectorset") {
        vectorInput = parseVectorElements(vectorText);
        const dimension = Number(vectorDimension);
        if (!Number.isInteger(dimension) || dimension < 1) {
          throw new Error("Vector Set 维度必须是正整数。");
        }
        if (vectorInput.some((element) => element.vector_values?.length !== dimension)) {
          throw new Error("每个 Vector Set 元素的维度必须与设置值一致。");
        }
      } else {
        value = parseValue(kind, stringValue, collectionText, jsonText, streamText, stringFormat, collectionFormat);
      }
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : "数据格式无效。");
      return;
    }

    const requestConnectionId = connectionId;
    setSubmitting(true);
    setError(null);
    try {
      let detail: KeyValue;
      if (kind === "array" && arrayInput) {
        detail = await createArray({
          connection_id: requestConnectionId,
          key: normalizedKey,
          ...arrayInput,
          ttl_ms: ttlMs,
        } satisfies CreateArrayInput);
      } else if (kind === "vectorset" && vectorInput) {
        detail = await createVectorSet({
          connection_id: requestConnectionId,
          key: normalizedKey,
          dimension: Number(vectorDimension),
          quantization: vectorQuantization.trim() || null,
          elements: vectorInput,
          ttl_ms: ttlMs,
        } satisfies CreateVectorSetInput);
      } else if (value) {
        detail = await createKey({
          connection_id: requestConnectionId,
          key: normalizedKey,
          value,
          ttl_ms: ttlMs,
        } satisfies CreateKeyInput);
      } else {
        throw new Error("创建数据格式无效。");
      }
      if (
        mountedRef.current &&
        connectionRef.current === requestConnectionId
      ) {
        onCreated(detail);
      }
    } catch (caught) {
      if (mountedRef.current && connectionRef.current === requestConnectionId) {
        setError(browserErrorMessage(caught, "创建键失败，请稍后重试。"));
      }
    } finally {
      if (mountedRef.current && connectionRef.current === requestConnectionId) {
        setSubmitting(false);
      }
    }
  };

  return createPortal(
    <div className="browser-add-key-backdrop redis-portal" data-theme={theme} onClick={(event) => {
      if (event.target === event.currentTarget && !isBusy) onCancel();
    }}>
      <form ref={dialogRef} className="browser-add-key" role="dialog" aria-modal="true" aria-labelledby={titleId}
        tabIndex={-1} onSubmit={(event) => void handleSubmit(event)} aria-busy={isBusy}>
        <div className="browser-add-key-heading">
          <div>
            <p className="eyebrow">CREATE</p>
            <h2 id={titleId}>新增键</h2>
          </div>
          <button type="button" className="button button-quiet" onClick={onCancel} disabled={isBusy}>
            取消
          </button>
        </div>
        <div className="browser-add-key-grid">
          <div className="module-tab-content">
          <label className="field">
            <span>键名</span>
            <input
              ref={keyInputRef}
              autoCapitalize="off"
              autoCorrect="off"
              value={key}
              onChange={(event) => setKey(event.target.value)}
              disabled={isBusy}
              spellCheck={false}
            />
          </label>
          {formatSelect("键名编码", keyFormat, (next) => changeFormat(key, keyFormat, next, setKey, setKeyFormat, true))}
          </div>
          <label className="field">
            <span>数据类型</span>
            <Select value={kind} onChange={(event) => setKind(event.target.value as CreateValueKind)} disabled={isBusy}>
              <option value="string">String</option>
              <option value="hash">Hash</option>
              <option value="list">List</option>
              <option value="set">Set</option>
              <option value="zset">Sorted Set</option>
              <option value="json">JSON</option>
              <option value="stream">Stream</option>
              {arraySupported ? <option value="array">Array</option> : null}
              {vectorSetSupported ? <option value="vectorset">Vector Set</option> : null}
            </Select>
          </label>
        </div>

        <div className="browser-add-key-example">
          <button type="button" className="button button-secondary" onClick={handleFillExample} disabled={isBusy}>
            添加示例数据
          </button>
          <p>按当前类型填充，内容可继续编辑。</p>
        </div>

        {kind === "string" ? (
          <><label className="field">
            <span>字符串值</span>
            <textarea autoCapitalize="off" autoCorrect="off" value={stringValue} onChange={(event) => setStringValue(event.target.value)} disabled={isBusy} />
          </label>{formatSelect("字符串值编码", stringFormat, (next) => changeFormat(stringValue, stringFormat, next, setStringValue, setStringFormat))}</>
        ) : null}
        {kind === "json" ? (
          <label className="field">
            <span>JSON 文档</span>
            <textarea autoCapitalize="off" autoCorrect="off" value={jsonText} onChange={(event) => setJsonText(event.target.value)} disabled={isBusy} spellCheck={false} />
          </label>
        ) : null}
        {kind === "stream" ? (
          <label className="field">
            <span>Stream 条目 JSON</span>
            <textarea autoCapitalize="off" autoCorrect="off" value={streamText} onChange={(event) => setStreamText(event.target.value)} disabled={isBusy} spellCheck={false} />
          </label>
        ) : null}
        {kind === "array" ? (
          <>
            <label className="field">
              <span>Array 创建模式</span>
              <Select value={arrayMode} onChange={(event) => setArrayMode(event.target.value as "contiguous" | "sparse")} disabled={isBusy}>
                <option value="contiguous">连续索引</option>
                <option value="sparse">稀疏索引</option>
              </Select>
            </label>
            {arrayMode === "contiguous" ? (
              <label className="field">
                <span>Array 起始索引</span>
                <input autoCapitalize="off" autoCorrect="off" aria-label="Array 起始索引" value={arrayStartIndex} onChange={(event) => setArrayStartIndex(event.target.value)} disabled={isBusy} inputMode="numeric" />
              </label>
            ) : null}
            <label className="field">
              <span>Array 值</span>
              <textarea autoCapitalize="off" autoCorrect="off" aria-label="Array 值" value={collectionText} onChange={(event) => setCollectionText(event.target.value)} disabled={isBusy} placeholder={arrayMode === "sparse" ? "index=value" : "每行一个值"} spellCheck={false} />
            </label>
          </>
        ) : null}
        {kind === "vectorset" ? (
          <>
            <div className="browser-add-key-grid">
              <label className="field"><span>Vector Set 维度</span><input autoCapitalize="off" autoCorrect="off" aria-label="Vector Set 维度" type="number" min="1" step="1" value={vectorDimension} onChange={(event) => setVectorDimension(event.target.value)} disabled={isBusy} /></label>
              <label className="field"><span>量化类型（可选）</span><input autoCapitalize="off" autoCorrect="off" value={vectorQuantization} onChange={(event) => setVectorQuantization(event.target.value)} disabled={isBusy} placeholder="f32" /></label>
            </div>
            <label className="field"><span>Vector Set 元素</span><textarea autoCapitalize="off" autoCorrect="off" aria-label="Vector Set 元素" value={vectorText} onChange={(event) => setVectorText(event.target.value)} disabled={isBusy} placeholder={'每行 name|[0.1,0.2]'} spellCheck={false} /></label>
          </>
        ) : null}
        {kind !== "string" && kind !== "json" && kind !== "stream" && kind !== "array" && kind !== "vectorset" ? (
          <>{formatSelect("集合值编码", collectionFormat, changeCollectionFormat)}<label className="field">
            <span>{collectionFormat !== "utf8" ? "集合值（JSON 数组）" : kind === "hash" || kind === "zset" ? "集合值（每行一项）" : "集合值（每行一个）"}</span>
            <textarea
              autoCapitalize="off"
              autoCorrect="off"
              value={collectionText}
              onChange={(event) => setCollectionText(event.target.value)}
              disabled={isBusy}
              placeholder={collectionFormat !== "utf8" ? kind === "hash" ? '[{"field":"","value":""}]' : kind === "zset" ? '[{"member":"","score":1}]' : '[""]' : kind === "hash" ? "field=value" : kind === "zset" ? "member=1" : "item"}
              spellCheck={false}
            />
          </label>{collectionFormat !== "utf8" && <p className="form-help">使用 JSON 数组；字段名、成员和值按所选编码填写，空字符串表示零字节。Hash 使用 field / value，Sorted Set 使用 member / score。</p>}</>
        ) : null}
        <div className="browser-add-key-footer">
          <label className="field">
            <span>TTL（毫秒，可选）</span>
            <input autoCapitalize="off" autoCorrect="off" type="number" min="0" step="1" value={ttlText} onChange={(event) => setTtlText(event.target.value)} disabled={isBusy} />
          </label>
          <button type="submit" className="button button-primary" disabled={isBusy}>
            {submitting ? "创建中…" : "创建键"}
          </button>
        </div>
        {error ? <Toast kind="error" message={error} onClose={() => setError(null)} resetKey={errorToken} /> : null}
      </form>
    </div>, document.body,
  );
}

export default AddKey;
