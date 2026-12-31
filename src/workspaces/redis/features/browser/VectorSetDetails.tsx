import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import Toast from "../../components/Toast";
import { useEffect, useRef, useState } from "react";
import { useConfirmDialog } from "../../components/useConfirmDialog";

import {
  addVectorSetElements,
  deleteVectorSetAttributes,
  deleteVectorSetElements,
  getVectorSetElement,
  getVectorSetSummary,
  listVectorSetElements,
  searchVectorSet,
  setVectorSetAttributes,
} from "../../lib/tauri";
import type {
  JsonValue,
  VectorSetElement,
  VectorSetElementPayload,
  VectorSetSummary,
} from "../../lib/types";
import { browserErrorMessage } from "./browserState";
import {
  applyVectorSetPage,
  applyVectorSimilarityResult,
  createVectorSetDetailState,
  isCurrentVectorSetRequest,
  type VectorSetDetailState,
  type VectorSetRequestToken,
} from "./vectorSetState";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { actionTableClass, boxedTableWrapClass, cardClass, cardHeadingClass, emptyTextClass, eyebrowClass, panelHeadingClass, statusNoticeClass, tagClass, valueCodeClass } from "../../components/classNames";

interface VectorSetDetailsProps {
  connectionId: string;
  keyName: string;
  initialSummary?: VectorSetSummary;
  disabled?: boolean;
  onBusyChange?: (busy: boolean) => void;
}

type VectorTab = "elements" | "similarity";
type QueryMode = "element" | "vector";

const VECTOR_PAGE_SIZE = 50;

function formatJson(value: unknown): string {
  return JSON.stringify(value, null, 2) ?? "null";
}

function compactJson(value: JsonValue | null): string {
  return value === null ? "—" : JSON.stringify(value) ?? "null";
}

function parseVector(text: string): number[] | null {
  try {
    const parsed: unknown = JSON.parse(text);
    if (
      !Array.isArray(parsed) ||
      parsed.length === 0 ||
      parsed.some((value) => typeof value !== "number" || !Number.isFinite(value))
    ) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

function parseAttributes(text: string): JsonValue | null {
  if (text.trim() === "") {
    return null;
  }
  try {
    return JSON.parse(text) as JsonValue;
  } catch {
    return null;
  }
}

function downloadBase64(value: string, fileName: string) {
  const binary = window.atob(value);
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  const url = window.URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = fileName;
  anchor.click();
  window.URL.revokeObjectURL(url);
}

function VectorSummaryCards({ summary }: { summary: VectorSetSummary | null }) {
  const cards = [
    ["元素总数", summary?.total ?? "—"],
    ["向量维度", summary?.dimension === null || summary?.dimension === undefined ? "—" : String(summary.dimension)],
    ["量化类型", summary?.quantization ?? "—"],
  ];
  return (
    <div className="grid grid-cols-3 gap-2" aria-label="Vector Set 摘要">
      {cards.map(([label, value]) => (
        <div className="grid min-w-0 gap-1 rounded-sm border border-border bg-surface-subtle p-2.5 [&>span]:text-[11px] [&>span]:text-muted-foreground [&>strong]:truncate [&>strong]:font-mono [&>strong]:text-xs [&>strong]:font-medium" key={label}>
          <span>{label}</span>
          <strong>{value}</strong>
        </div>
      ))}
    </div>
  );
}

export function VectorSetDetails({
  connectionId,
  keyName,
  initialSummary,
  disabled = false,
  onBusyChange,
}: VectorSetDetailsProps) {
  const [state, setState] = useState<VectorSetDetailState>(() =>
    createVectorSetDetailState(initialSummary ?? null),
  );
  const [selectedDetails, setSelectedDetails] = useState<VectorSetElement | null>(null);
  const [attributesDraft, setAttributesDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [addName, setAddName] = useState("");
  const [addVectorText, setAddVectorText] = useState("[]");
  const [addAttributesText, setAddAttributesText] = useState("");
  const [queryMode, setQueryMode] = useState<QueryMode>("element");
  const [queryElement, setQueryElement] = useState("");
  const [queryVectorText, setQueryVectorText] = useState("[]");
  const [queryCount, setQueryCount] = useState("10");
  const [queryWithAttributes, setQueryWithAttributes] = useState(true);
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    connectionId, keyName, disabled, busy, state.activeTab, state.selectedElements,
    state.selectedElement, selectedDetails?.name, attributesDraft,
  ]));
  const confirmationRef = useRef(confirm);
  confirmationRef.current = confirm;
  const inFlight = useRef(false);
  const requestRef = useRef<VectorSetRequestToken | null>(null);
  const requestIdRef = useRef(0);

  const beginRequest = (tab: VectorTab = state.activeTab): VectorSetRequestToken => {
    const token: VectorSetRequestToken = {
      connectionId,
      key: keyName,
      requestId: requestIdRef.current + 1,
    };
    requestIdRef.current = token.requestId;
    requestRef.current = token;
    inFlight.current = true;
    setBusy(true);
    setState((current) => ({ ...current, activeTab: tab, loading: true, error: null }));
    return token;
  };

  const isCurrent = (token: VectorSetRequestToken) =>
    isCurrentVectorSetRequest(requestRef.current, token);

  const finishRequest = (token: VectorSetRequestToken) => {
    if (isCurrent(token)) {
      inFlight.current = false;
      setBusy(false);
      setState((current) => ({ ...current, loading: false }));
    }
  };

  const loadPageData = async (
    token: VectorSetRequestToken,
    start: string | null,
    replace: boolean,
  ) => {
    const [summary, page] = await Promise.all([
      getVectorSetSummary({ connection_id: token.connectionId, key: token.key }),
      listVectorSetElements({
        connection_id: token.connectionId,
        key: token.key,
        start,
        end: null,
        limit: VECTOR_PAGE_SIZE,
      }),
    ]);
    if (!isCurrent(token)) {
      return;
    }
    setState((current) => applyVectorSetPage({ ...current, summary }, page, replace));
  };

  useEffect(() => {
    setState(createVectorSetDetailState(initialSummary ?? null));
    setSelectedDetails(null);
    setAttributesDraft("");
    const token: VectorSetRequestToken = {
      connectionId,
      key: keyName,
      requestId: requestIdRef.current + 1,
    };
    requestIdRef.current = token.requestId;
    requestRef.current = token;
    inFlight.current = true;
    setBusy(true);
    setState((current) => ({ ...current, loading: true }));
    void loadPageData(token, null, true)
      .catch((caught) => {
        if (isCurrent(token)) {
          setState((current) => ({
            ...current,
            loading: false,
            error: browserErrorMessage(caught, "读取 Vector Set 失败，请稍后重试。"),
          }));
        }
      })
      .finally(() => finishRequest(token));
    return () => {
      requestIdRef.current += 1;
      requestRef.current = null;
      inFlight.current = false;
    };
    // The initial summary is a seed only; key changes own this request lifecycle.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionId, keyName]);

  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const reloadFirstPage = async (token: VectorSetRequestToken) => {
    await loadPageData(token, null, true);
    if (isCurrent(token)) {
      setSelectedDetails(null);
      setAttributesDraft("");
    }
  };

  const handleLoadMore = async () => {
    const cursor = state.page?.cursor;
    if (!state.page?.has_more || !cursor || busy || disabled) {
      return;
    }
    const token = beginRequest("elements");
    try {
      await loadPageData(token, cursor, false);
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: browserErrorMessage(caught, "加载更多 Vector Set 元素失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleSelectElement = async (name: string) => {
    const token = beginRequest(state.activeTab);
    try {
      const element = await getVectorSetElement({
        connection_id: connectionId,
        key: keyName,
        element: name,
      });
      if (isCurrent(token)) {
        setSelectedDetails(element);
        setAttributesDraft(formatJson(element.attributes));
        setState((current) => ({ ...current, selectedElement: name, loading: false }));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: browserErrorMessage(caught, "读取 Vector Set 元素失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleAddElement = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const name = addName.trim();
    const vector = parseVector(addVectorText);
    const attributes = parseAttributes(addAttributesText);
    if (name === "" || vector === null || (addAttributesText.trim() !== "" && attributes === null)) {
      setState((current) => ({
        ...current,
        error: "元素名称不能为空，向量必须是有限数字 JSON 数组，属性 JSON 必须有效。",
      }));
      return;
    }
    const payload: VectorSetElementPayload = {
      name,
      vector_values: vector,
      vector_fp32_base64: null,
      attributes,
    };
    const token = beginRequest("elements");
    try {
      await addVectorSetElements({ connection_id: connectionId, key: keyName, elements: [payload] });
      await reloadFirstPage(token);
      if (isCurrent(token)) {
        setAddName("");
        setAddVectorText("[]");
        setAddAttributesText("");
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: browserErrorMessage(caught, "添加 Vector Set 元素失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleDeleteSelected = async () => {
    if (busy || disabled || inFlight.current || state.selectedElements.length === 0) return;
    const previousRequest = requestRef.current;
    const elements = [...state.selectedElements];
    const accepted = await confirm(`确定删除选中的 ${elements.length} 个 Vector Set 元素吗？`);
    if (!accepted || confirmationRef.current !== confirm || !previousRequest || !isCurrent(previousRequest) || inFlight.current) return;
    const token = beginRequest("elements");
    try {
      await deleteVectorSetElements({
        connection_id: connectionId,
        key: keyName,
        elements,
      });
      if (!isCurrent(token)) return;
      await reloadFirstPage(token);
      if (isCurrent(token)) {
        setState((current) => ({ ...current, selectedElements: [] }));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: browserErrorMessage(caught, "删除 Vector Set 元素失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleSaveAttributes = async () => {
    if (!selectedDetails) {
      return;
    }
    const attributes = parseAttributes(attributesDraft);
    if (attributes === null) {
      setState((current) => ({ ...current, error: "属性必须是有效 JSON；清空属性请使用删除属性。" }));
      return;
    }
    const token = beginRequest(state.activeTab);
    try {
      const element = await setVectorSetAttributes({
        connection_id: connectionId,
        key: keyName,
        element: selectedDetails.name,
        attributes,
      });
      if (isCurrent(token)) {
        setSelectedDetails(element);
        setAttributesDraft(formatJson(element.attributes));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({ ...current, loading: false, error: browserErrorMessage(caught, "保存属性失败，请稍后重试。") }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleDeleteAttributes = async () => {
    if (busy || disabled || inFlight.current || !selectedDetails) return;
    const previousRequest = requestRef.current;
    const accepted = await confirm(`确定清除元素“${selectedDetails.name}”的属性吗？`, { title: "确认清除属性", confirmLabel: "确认清除" });
    if (!accepted || confirmationRef.current !== confirm || !previousRequest || !isCurrent(previousRequest) || inFlight.current) return;
    const token = beginRequest(state.activeTab);
    try {
      await deleteVectorSetAttributes({
        connection_id: connectionId,
        key: keyName,
        element: selectedDetails.name,
      });
      if (isCurrent(token)) {
        setSelectedDetails({ ...selectedDetails, attributes: null });
        setAttributesDraft("null");
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({ ...current, loading: false, error: browserErrorMessage(caught, "清除属性失败，请稍后重试。") }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleSearch = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const count = Number(queryCount);
    const vector = queryMode === "vector" ? parseVector(queryVectorText) : null;
    if (!Number.isInteger(count) || count < 1 || count > 200 || (queryMode === "element" ? queryElement.trim() === "" : vector === null)) {
      setState((current) => ({ ...current, error: "查询元素不能为空，向量必须是有效数组，数量必须是 1 到 200。" }));
      return;
    }
    const token = beginRequest("similarity");
    try {
      const result = await searchVectorSet({
        connection_id: connectionId,
        key: keyName,
        by_element: queryMode === "element" ? queryElement.trim() : null,
        by_vector: vector,
        by_vector_base64: null,
        count,
        with_attributes: queryWithAttributes,
      });
      if (isCurrent(token)) {
        setState((current) => applyVectorSimilarityResult(current, result));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({ ...current, loading: false, error: browserErrorMessage(caught, "Vector 相似度搜索失败，请稍后重试。") }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const selectedSet = new Set(state.selectedElements);

  return (
    <section className="grid gap-3.5" aria-labelledby="vector-set-details-title" aria-busy={busy || disabled}>
      {confirmationDialog}
      <div className={cn(panelHeadingClass, "items-center flex-wrap")}>
        <div>
          <p className={eyebrowClass}>REDIS MODULE</p>
          <h3 id="vector-set-details-title">Vector Set</h3>
        </div>
        <span className={tagClass}>V*</span>
      </div>
      <VectorSummaryCards summary={state.summary} />
      <Tabs value={state.activeTab} onValueChange={(value) => setState((current) => ({ ...current, activeTab: value as typeof current.activeTab }))} className="contents">
      <TabsList className="justify-self-start" aria-label="Vector Set 视图">
        <TabsTrigger value="elements" disabled={busy || disabled} className="text-xs">元素</TabsTrigger>
        <TabsTrigger value="similarity" disabled={busy || disabled} className="text-xs">相似度搜索</TabsTrigger>
      </TabsList>
      {state.error ? <Toast kind="error" message={state.error} onClose={() => setState((current) => ({ ...current, error: null }))} resetKey={state} /> : null}
      <TabsContent value="elements" className="mt-0 grid min-w-0 gap-3">
          <form className={cn(cardClass, "content-start [&>button]:justify-self-start")} onSubmit={(event) => void handleAddElement(event)}>
            <div className={cardHeadingClass}><h4>添加元素</h4><span>VADD</span></div>
            <div className="grid grid-cols-2 gap-2.5">
              <FormField label="名称">{(control) => <Input {...control} size="compact" value={addName} onChange={(event) => setAddName(event.target.value)} disabled={busy || disabled} />}</FormField>
              <FormField label="向量 JSON">{(control) => <Input {...control} size="compact" value={addVectorText} onChange={(event) => setAddVectorText(event.target.value)} disabled={busy || disabled} />}</FormField>
            </div>
            <FormField label="属性 JSON（可选）">{(control) => <Input {...control} size="compact" value={addAttributesText} onChange={(event) => setAddAttributesText(event.target.value)} disabled={busy || disabled} placeholder='{"label":"demo"}' />}</FormField>
            <Button variant="outline" size="compact" type="submit" disabled={busy || disabled}>添加元素</Button>
          </form>
          <div className="flex items-center justify-between gap-2.5 py-0.5 text-[11px] text-muted-foreground">
            <span>{state.selectedElements.length > 0 ? `已选择 ${state.selectedElements.length} 个元素` : "可多选元素后批量删除"}</span>
            <Button variant="destructive-outline" size="compact" onClick={() => void handleDeleteSelected()} disabled={busy || disabled || state.selectedElements.length === 0}>删除选中</Button>
          </div>
          {state.page && state.page.elements.length > 0 ? (
            <div className={boxedTableWrapClass}>
              <table className={cn(actionTableClass, "min-w-[520px]")}><caption>Vector Set 元素</caption><thead><tr><th scope="col">选择</th><th scope="col">名称</th><th scope="col">属性</th><th scope="col">操作</th></tr></thead><tbody>{state.page.elements.map((element) => <tr key={element.name}><td><Checkbox aria-label={`选择元素 ${element.name}`} checked={selectedSet.has(element.name)} onChange={() => setState((current) => ({ ...current, selectedElements: selectedSet.has(element.name) ? current.selectedElements.filter((name) => name !== element.name) : [...current.selectedElements, element.name] }))} disabled={busy || disabled} /></td><td><code>{element.name}</code></td><td><code className={valueCodeClass}>{compactJson(element.attributes)}</code></td><td><Button variant="ghost" size="compact" onClick={() => void handleSelectElement(element.name)} disabled={busy || disabled}>查看</Button></td></tr>)}</tbody></table>
            </div>
          ) : !state.loading ? <p className={emptyTextClass}>当前 Vector Set 没有元素。</p> : <p role="status" className={statusNoticeClass}>正在读取元素…</p>}
          {state.page?.has_more ? <Button variant="outline" size="compact" className="w-full" onClick={() => void handleLoadMore()} disabled={busy || disabled}>{busy ? "加载中…" : "加载更多"}</Button> : null}
          {selectedDetails ? (
            <section className={cn(cardClass, "mt-0.5")} aria-labelledby="vector-element-title">
              <div className={cardHeadingClass}><h4 id="vector-element-title">元素详情：{selectedDetails.name}</h4><Button variant="ghost" size="compact" onClick={() => setSelectedDetails(null)} disabled={busy || disabled}>关闭</Button></div>
              <div className="flex min-w-0 items-center gap-2.5 border-y border-border py-2 [&>code]:truncate [&>code]:text-[11px] [&>span]:text-[11px] [&>span]:text-muted-foreground"><span>向量</span><code>{selectedDetails.vector_base64 ? `${selectedDetails.vector_base64.slice(0, 48)}…` : "未读取"}</code></div>
              <FormField label="属性 JSON">{(control) => <Textarea {...control} size="compact" value={attributesDraft} onChange={(event) => setAttributesDraft(event.target.value)} disabled={busy || disabled} rows={5} />}</FormField>
              <div className="flex gap-1.5"><Button size="compact" onClick={() => void handleSaveAttributes()} disabled={busy || disabled}>保存属性</Button><Button variant="destructive-outline" size="compact" onClick={() => void handleDeleteAttributes()} disabled={busy || disabled}>清除属性</Button>{selectedDetails.vector_base64 ? <Button variant="outline" size="compact" onClick={() => { try { downloadBase64(selectedDetails.vector_base64 ?? "", `${selectedDetails.name}.fp32`); } catch { setState((current) => ({ ...current, error: "向量下载失败，请稍后重试。" })); } }} disabled={busy || disabled}>下载 FP32</Button> : null}</div>
            </section>
          ) : null}
      </TabsContent>
      <TabsContent value="similarity" className="mt-0 grid min-w-0 gap-3">
          <form className={cn(cardClass, "items-end")} onSubmit={(event) => void handleSearch(event)}>
            <div className="grid gap-2.5 grid-cols-3">
              <FormField label="查询方式">{(control) => <OptionSelect {...control} value={queryMode} disabled={busy || disabled} onChange={(value) => setQueryMode(value as QueryMode)} options={[{ value: "element", label: "按元素" }, { value: "vector", label: "按向量" }]} />}</FormField>
              {queryMode === "element" ? <FormField label="元素名称">{(control) => <Input {...control} size="compact" value={queryElement} onChange={(event) => setQueryElement(event.target.value)} disabled={busy || disabled} />}</FormField> : <FormField label="向量 JSON">{(control) => <Input {...control} size="compact" value={queryVectorText} onChange={(event) => setQueryVectorText(event.target.value)} disabled={busy || disabled} />}</FormField>}
              <FormField label="返回数量">{(control) => <Input {...control} size="compact" type="number" min="1" max="200" value={queryCount} onChange={(event) => setQueryCount(event.target.value)} disabled={busy || disabled} />}</FormField>
            </div>
            <div className="flex flex-wrap items-center gap-2.5 text-xs text-muted-foreground"><Checkbox checked={queryWithAttributes} onChange={(event) => setQueryWithAttributes(event.target.checked)} disabled={busy || disabled} className="text-xs">返回属性</Checkbox><Button size="compact" type="submit" disabled={busy || disabled}>执行搜索</Button></div>
          </form>
          {state.similarity ? (
            <div className={boxedTableWrapClass}><table className={cn(actionTableClass, "min-w-[520px]")}><caption>相似度结果</caption><thead><tr><th scope="col">元素</th><th scope="col">距离</th><th scope="col">属性</th><th scope="col">操作</th></tr></thead><tbody>{state.similarity.matches.map((match) => <tr key={match.name}><td><code>{match.name}</code></td><td><code>{match.score !== null && Number.isFinite(match.score) ? match.score.toFixed(6) : "—"}</code></td><td><code className={valueCodeClass}>{compactJson(match.attributes)}</code></td><td><Button variant="ghost" size="compact" onClick={() => void handleSelectElement(match.name)} disabled={busy || disabled}>查看</Button></td></tr>)}</tbody></table></div>
          ) : <p className={emptyTextClass}>输入元素或向量后执行相似度搜索。</p>}
      </TabsContent>
      </Tabs>
    </section>
  );
}

export default VectorSetDetails;
