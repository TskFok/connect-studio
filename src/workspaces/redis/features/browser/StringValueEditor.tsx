import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useEffect, useRef, useState } from "react";
import { decodeStringValue, encodeStringValue, getStringValue, setStringValue } from "./valueCodecApi";
import { isStructuredFormat } from "./codecFormats";
import type { StringValue, StringValueSaved, ValueCompression, DisplayFormat } from "./valueCodecApi";
import { browserErrorMessage } from "./browserState";
import { useTransientFeedback } from "../../components/useTransientFeedback";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { formActionsClass, helpClass } from "../../components/classNames";
export interface StringValueEditorProps {
  connectionId: string;
  keyName: string;
  disabled?: boolean;
  onBusyChange?: (busy: boolean) => void;
  onSaved?: (result: StringValueSaved) => void;
}
const FORMATS: [DisplayFormat, string][] = [
  ["utf8", "UTF-8"], ["json", "JSON"], ["ascii", "ASCII"], ["hex", "Hex"],
  ["binary", "Binary"], ["base64", "Base64"], ["msgpack", "MessagePack / LZ4（只读）"],
  ["protobuf", "Protobuf（无 schema，只读）"],
  ["php", "PHP serialized（只读）"],
];
const COMPRESSIONS: [ValueCompression, string][] = [["none", "无压缩"], ["gzip", "Gzip"], ["zlib", "Zlib"], ["deflate", "Raw Deflate"]];

export default function StringValueEditor(props: StringValueEditorProps) {
  return <StringValueEditorScope key={JSON.stringify([props.connectionId, props.keyName])} {...props} />;
}

function StringValueEditorScope({ connectionId, keyName, disabled = false, onBusyChange, onSaved }: StringValueEditorProps) {
  const [raw, setRaw] = useState<StringValue | null>(null);
  const [format, setFormat] = useState<DisplayFormat>("utf8");
  const [compression, setCompression] = useState<ValueCompression>("none");
  const [draft, setDraft] = useState("");
  const [decoded, setDecoded] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [hasDecoded, setHasDecoded] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [notice, setNotice, noticeToken] = useTransientFeedback();
  const generation = useRef(0);
  const writing = useRef(false);
  const mounted = useRef(false);
  const busyCallback = useRef(onBusyChange);
  busyCallback.current = onBusyChange;
  const dirty = draft !== decoded;
  const busy = loading || saving;
  const readOnly = raw?.truncated || isStructuredFormat(format);

  useEffect(() => { busyCallback.current?.(busy); }, [busy]);
  useEffect(() => {
    mounted.current = true;
    void load();
    return () => { mounted.current = false; generation.current += 1; busyCallback.current?.(false); };
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 仅挂载时加载一次
  }, []);

  async function show(value: StringValue, nextFormat: DisplayFormat, nextCompression: ValueCompression, token: number, fallback = false) {
    let result;
    let actualFormat = nextFormat;
    try {
      result = await decodeStringValue({ base64: value.base64, format: nextFormat, compression: nextCompression });
      // Textareas normalize CR to LF. Keep byte-editable text out of the DOM
      // when that normalization could silently change the stored Redis value.
      if ((nextFormat === "utf8" || nextFormat === "ascii") && result.text.includes("\r")) {
        throw new Error("文本包含回车字节，请使用 Hex 或 Base64 编辑以保留原始字节。");
      }
    } catch (reason) {
      if (!fallback || nextFormat !== "utf8" || nextCompression !== "none") throw reason;
      actualFormat = "hex";
      result = await decodeStringValue({ base64: value.base64, format: "hex", compression: "none" });
    }
    if (!mounted.current || generation.current !== token) return;
    setFormat(actualFormat); setCompression(nextCompression);
    setDraft(result.text); setDecoded(result.text); setHasDecoded(true);
  }

  async function load() {
    const token = ++generation.current;
    setLoading(true); setError(null); setNotice(null); setHasDecoded(false);
    try {
      const value = await getStringValue({ connection_id: connectionId, key: keyName });
      if (!mounted.current || generation.current !== token) return;
      setRaw(value);
      await show(value, format, compression, token, true);
    } catch (reason) {
      if (mounted.current && generation.current === token) setError(browserErrorMessage(reason, "读取或解码 String 失败，请切换格式或重试。"));
    } finally {
      if (mounted.current && generation.current === token) setLoading(false);
    }
  }

  async function changeView(nextFormat: DisplayFormat, nextCompression: ValueCompression) {
    if (!raw || busy || disabled || dirty) return;
    const token = ++generation.current;
    setLoading(true); setError(null); setNotice(null); setHasDecoded(false);
    // A failed format remains selected so the user can explicitly choose another format.
    setFormat(nextFormat); setCompression(nextCompression); setDraft(""); setDecoded("");
    try { await show(raw, nextFormat, nextCompression, token); }
    catch { if (mounted.current && token === generation.current) setError("无法按所选格式解码，或数据超过解码限额。原始字节已保留，请切换 Hex 或 Base64 查看。"); }
    finally { if (mounted.current && token === generation.current) setLoading(false); }
  }

  async function save() {
    if (disabled || busy || writing.current || readOnly || !raw || !hasDecoded || !dirty) return;
    const token = generation.current;
    writing.current = true; setSaving(true); setError(null); setNotice(null);
    try {
      const base64 = await encodeStringValue({ text: draft, format, compression });
      // Switching away while a local encoder runs must not dispatch a Redis mutation.
      if (!mounted.current || generation.current !== token) return;
      const result = await setStringValue({ connection_id: connectionId, key: keyName, base64 });
      if (!mounted.current || generation.current !== token) return;
      setRaw({ base64, total_bytes: result.byte_length, ttl_ms: result.ttl_ms, truncated: false });
      setDecoded(draft); setNotice("值已保存，保留原 TTL。"); onSaved?.(result);
    } catch (reason) {
      if (mounted.current && generation.current === token) setError(browserErrorMessage(reason, "值格式无效或保存失败，草稿已保留。"));
    } finally {
      if (mounted.current && generation.current === token) { writing.current = false; setSaving(false); }
    }
  }

  return <section className="grid gap-3.5 min-w-0" aria-label="String 解码器" aria-busy={busy}>
    <div className="flex flex-wrap items-end gap-2.5 [&>div]:flex-[1_1_160px]">
      <FormField label="值格式">
        {(control) => (
          <OptionSelect {...control} aria-label="值格式" value={format} disabled={disabled || busy || dirty || !raw} onChange={(value) => void changeView(value as DisplayFormat, compression)} options={FORMATS.map(([value, label]) => ({ value: value, label: label, disabled: !!raw?.truncated && (isStructuredFormat(value) || value === "json") }))} />
        )}
      </FormField>
      <FormField label="压缩格式">
        {(control) => (
          <OptionSelect {...control} aria-label="压缩格式" value={compression} disabled={disabled || busy || dirty || !raw || raw.truncated} onChange={(value) => void changeView(format, value as ValueCompression)} options={COMPRESSIONS.map(([value, label]) => ({ value: value, label: label }))} />
        )}
      </FormField>
      <Button variant="outline" size="compact" onClick={() => void load()} disabled={disabled || busy || dirty}>重新读取</Button>
    </div>
    {raw && <p className={helpClass}>原始值 {raw.total_bytes.toLocaleString()} 字节{raw.truncated ? "；仅预览前 4 MiB，已禁用保存，避免覆盖完整值。" : "；解码与解压在本机执行。"}</p>}
    {format === "protobuf" && <p className={helpClass}>按字段编号推测内容；没有 schema 时，字符串、字节和数值类型无法唯一确定。原始字节可在 Hex / Base64 中查看。</p>}
    {format === "msgpack" && <p className={helpClass}>支持标准 MessagePack 与 MessagePack-CSharp LZ4；解码结果只读，原始字节可在 Hex / Base64 中编辑。</p>}
    {format === "php" && <p className={helpClass}>PHP 对象、枚举、引用和自定义序列化内容按带标记的数据展示，不创建类实例或展开引用。gzcompress 数据可选择 Zlib 解压；原始字节可在 Hex / Base64 中查看。</p>}
    {loading && <p>正在读取和解码 String…</p>}
    {hasDecoded && <FormField label="String 值">{(control) => <Textarea {...control} size="compact" aria-label="String 值" rows={12} value={draft} readOnly={!!readOnly} disabled={disabled || busy} onChange={(event) => { setDraft(event.target.value); setError(null); setNotice(null); }} />}</FormField>}
    {dirty && <p className={helpClass}>草稿未保存；保存或放弃修改后可切换格式。</p>}
    {error && <Toast kind="error" message={error} onClose={() => setError(null)} resetKey={errorToken} />}
    {notice && <Toast kind="success" message={notice} onClose={() => setNotice(null)} resetKey={noticeToken} />}
    <div className={cn(formActionsClass, "justify-end")}>
      <Button size="compact" onClick={() => void save()} disabled={disabled || busy || !!readOnly || !hasDecoded || !dirty}>保存值</Button>
      <Button variant="outline" size="compact" disabled={disabled || busy || !dirty} onClick={() => { setDraft(decoded); setError(null); setNotice(null); }}>放弃修改</Button>
    </div>
  </section>;
}
