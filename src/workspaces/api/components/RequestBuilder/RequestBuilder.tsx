import { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import { message } from '@tauri-apps/plugin-dialog';
import { Check, Copy, X } from 'lucide-react';
import { useResponseStore } from '../../stores/responseStore';
import { useRequestStore } from '../../stores/requestStore';
import type { BodyFormField, BodyFormFile, HttpMethod, BodyType, KeyValueField } from '../../types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { OptionSelect } from '@/components/ui/option-select';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { Textarea } from '@/components/ui/textarea';
import { mutedTextClass, rowDangerActionClass } from '../classNames';
import { FileSelectDialog } from '../dialogs/FileSelectDialog';
import { KeyValueTable, RowToggle } from '../KeyValueTable';
import { PromptDialog } from '../dialogs/PromptDialog';
import { EMPTY_BODY_FORM_FIELD, parseBodyFormInput } from '../../lib/bodyForm';
import { buildDisplayUrlFromQueryFields, parseUrlToBaseAndParams } from '../../lib/http';
import { buildCurlCommandFromRequest } from '../../lib/buildCurlCommand';
import { parseCurlCommand } from '../../lib/parseCurlCommand';
import { pickRequestFiles } from '../../lib/localFiles';
import { ignoreShortcut, topDialog } from '../../lib/shortcutScope';

const METHOD_OPTIONS = ([
  'GET',
  'POST',
  'PUT',
  'PATCH',
  'DELETE',
  'HEAD',
  'OPTIONS',
] satisfies HttpMethod[])
  .map((value) => ({ value, label: value }));

function fieldFiles(field: BodyFormField): BodyFormFile[] {
  if (field.files?.length) return field.files;
  if (!field.filePath) return [];
  return [{ path: field.filePath, name: field.value || field.filePath.replace(/^.*[/\\]/, '') }];
}

function updateFieldFiles(index: number, key: string, update: (files: BodyFormFile[]) => BodyFormFile[]) {
  const { bodyType, bodyFormFields, setBodyFormFields } = useRequestStore.getState();
  const field = bodyFormFields[index];
  if (bodyType !== 'form-data' || field?.type !== 'file' || field.key !== key) return;

  const next = [...bodyFormFields];
  next[index] = { ...field, files: update(fieldFiles(field)), filePath: undefined, value: '' };
  setBodyFormFields(next);
}

async function pickLocalFiles(multiple: boolean): Promise<string[]> {
  try {
    return await pickRequestFiles(multiple);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    try {
      await message('选择文件失败：' + detail, { title: 'Connect Studio', kind: 'error' });
    } catch (messageError) {
      console.error('选择文件失败', error, messageError);
    }
    return [];
  }
}

const BODY_TYPES: BodyType[] = ['form-data', 'x-www-form-urlencoded', 'raw', 'binary'];
const RAW_TYPES = [
  { value: 'json', label: 'JSON' },
  { value: 'text', label: 'Text' },
  { value: 'xml', label: 'XML' },
] as const;
const FIELD_TYPES = [
  { value: 'text', label: 'Text' },
  { value: 'file', label: 'File' },
] as const;

/** 返回替换了第 index 项的新数组。 */
function patchAt<T>(rows: T[], index: number, patch: Partial<T>): T[] {
  return rows.map((row, i) => (i === index ? { ...row, ...patch } : row));
}

const tabPanelClass = 'mt-0 min-h-[120px] p-3';
const radioLabelClass = 'flex cursor-pointer items-center gap-1.5';

interface RequestBuilderProps {
  onSendHttp: () => void;
  onCancelHttp?: () => void;
  onConnectWs: () => void;
  onDisconnectWs: () => void;
  onConnectSse: () => void;
  onDisconnectSse: () => void;
  onSendWsMessage?: (msg: string) => void;
  wsConnected: boolean;
  sseConnected: boolean;
  workspaceActive?: boolean;
}

export function RequestBuilder({
  onSendHttp,
  onCancelHttp,
  onConnectWs,
  onDisconnectWs,
  onConnectSse,
  onDisconnectSse,
  onSendWsMessage,
  wsConnected,
  sseConnected,
  workspaceActive = true,
}: RequestBuilderProps) {
  const [wsMessage, setWsMessage] = useState('');
  const [copyCurlHint, setCopyCurlHint] = useState(false);
  const {
    protocol,
    method,
    url,
    headers,
    queryParams,
    body,
    bodyType,
    bodyFormFields,
    rawType,
    binaryPath,
    currentEndpointId,
    currentFavoriteId,
    currentHistoryId,
    setMethod,
    setUrl,
    setHeaders,
    setQueryParams,
    queryTrailingAmpersand,
    setQueryTrailingAmpersand,
    setBody,
    setBodyType,
    setBodyFormFields,
    setRawType,
    setBinaryPath,
    endpointRemark,
    setEndpointRemark,
    addHeader,
    removeHeader,
    addQueryParam,
    removeQueryParam,
    addBodyFormField,
    removeBodyFormField,
  } = useRequestStore();

  const displayUrl = useMemo(
    () =>
      buildDisplayUrlFromQueryFields(url, queryParams, {
        trailingAmpersand: queryTrailingAmpersand,
      }),
    [url, queryParams, queryTrailingAmpersand]
  );
  const [urlInputValue, setUrlInputValue] = useState(displayUrl);
  const [urlInputFocused, setUrlInputFocused] = useState(false);

  useEffect(() => {
    // 编辑过程中保留用户原始输入，避免被 URL 规范化回写导致光标跳动/输入卡顿。
    if (!urlInputFocused) setUrlInputValue(displayUrl);
  }, [displayUrl, urlInputFocused]);

  const handleUrlChange = useCallback(
    (value: string) => {
      const { base, params, trailingAmpersand } = parseUrlToBaseAndParams(value);
      setUrl(base);
      setQueryTrailingAmpersand(!!trailingAmpersand);
      if (params.length > 0) {
        const EMPTY_KV = { key: '', value: '', description: '', enabled: true };
        const next = params.map((p) => ({
          key: p.key,
          value: p.value,
          description: '',
          enabled: true,
          ...(p.value === '' && p.emptyValueHasTrailingEquals
            ? { queryEmptyShowsEquals: true as const }
            : {}),
        }));
        next.push({ ...EMPTY_KV });
        setQueryParams(next);
      } else {
        setQueryParams([{ key: '', value: '', description: '', enabled: true }]);
      }
    },
    [setUrl, setQueryParams, setQueryTrailingAmpersand]
  );

  const [activeTab, setActiveTab] = useState<'params' | 'headers' | 'body'>('params');
  const [fileModal, setFileModal] = useState<{
    index: number;
    fields: BodyFormField[];
    trigger: HTMLElement;
  } | null>(null);
  const fileField = fileModal && bodyFormFields[fileModal.index];
  const pendingPicker = useRef<Promise<string[]> | null>(null);
  const [bodyImportModalOpen, setBodyImportModalOpen] = useState(false);
  const [curlImportModalOpen, setCurlImportModalOpen] = useState(false);

  const isHttp = protocol === 'http';
  const isWs = protocol === 'ws';
  const isSse = protocol === 'sse';

  const httpLoading = useResponseStore(s => s.http.loading);
  const canCancel = isHttp && httpLoading && !!onCancelHttp;
  const handleSend = useCallback(() => {
    if (canCancel) return onCancelHttp();
    if (!url.trim()) return;
    if (isHttp) onSendHttp();
    else if (isWs) wsConnected ? onDisconnectWs() : onConnectWs();
    else if (isSse) sseConnected ? onDisconnectSse() : onConnectSse();
  }, [canCancel, onCancelHttp, url, isHttp, isWs, isSse, wsConnected, sseConnected, onSendHttp, onConnectWs, onDisconnectWs, onConnectSse, onDisconnectSse]);

  useEffect(() => {
    if (!workspaceActive) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !ignoreShortcut(e) && !topDialog()) {
        e.preventDefault();
        handleSend();
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [handleSend, workspaceActive]);

  useEffect(() => {
    if (!fileModal) return;
    const original = fileModal.fields[fileModal.index];
    // 行可重名。删除一行时 store 会保留后续行的对象引用。
    if (
      fileField?.type !== 'file' ||
      fileField.key !== original.key ||
      (fileField !== original && fileModal.fields.includes(fileField))
    ) {
      setFileModal(null);
    }
  }, [fileModal, fileField]);

  // 原生对话框可能在切换请求、关闭文件弹窗或卸载后才返回。
  useEffect(() => {
    pendingPicker.current = null;
    setFileModal(null);
  }, [activeTab, bodyType, protocol, url, currentEndpointId, currentFavoriteId, currentHistoryId]);

  useEffect(() => () => {
    pendingPicker.current = null;
  }, [fileModal, workspaceActive]);

  async function selectFiles(multiple: boolean) {
    if (pendingPicker.current) return [];
    const pending = pickLocalFiles(multiple);
    pendingPicker.current = pending;
    const paths = await pending;
    if (pendingPicker.current !== pending) return [];
    pendingPicker.current = null;
    return paths;
  }

  const sendWsMessage = () => {
    onSendWsMessage?.(wsMessage);
    setWsMessage('');
  };

  const getSendButtonLabel = () => {
    if (isHttp) return canCancel ? '取消' : '发送';
    if (isWs) return wsConnected ? '断开' : '连接';
    if (isSse) return sseConnected ? '断开' : '连接';
    return '发送';
  };

  const handleCopyCurl = useCallback(async () => {
    const st = useRequestStore.getState();
    if (!st.url.trim()) return;
    const resolved = st.getResolvedForSend();
    if (!resolved.url.trim()) return;
    const text = buildCurlCommandFromRequest({
      protocol: st.protocol,
      method: st.method,
      resolved,
      bodyType: st.bodyType,
      rawType: st.rawType,
    });
    const done = () => {
      setCopyCurlHint(true);
      window.setTimeout(() => setCopyCurlHint(false), 2000);
    };
    try {
      await navigator.clipboard.writeText(text);
      done();
    } catch {
      try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.left = '-9999px';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
        done();
      } catch {
        // ignore
      }
    }
  }, []);

  const handleImportBody = useCallback(
    (value: string) => {
      const fields = parseBodyFormInput(value);
      if (fields.length === 0) return;
      setBodyFormFields([...fields, { ...EMPTY_BODY_FORM_FIELD }]);
    },
    [setBodyFormFields]
  );

  const handleImportCurl = useCallback(
    (value: string) => {
      const parsed = parseCurlCommand(value);
      if (!parsed) return;

      const { base, params, trailingAmpersand } = parseUrlToBaseAndParams(parsed.url);
      const emptyQueryField = { key: '', value: '', description: '', enabled: true };
      const importedQueryParams = params.map((param) => ({
        key: param.key,
        value: param.value,
        description: '',
        enabled: true,
        ...(param.value === '' && param.emptyValueHasTrailingEquals
          ? { queryEmptyShowsEquals: true as const }
          : {}),
      }));

      useRequestStore.getState().applyCurl({
        ...parsed,
        url: base,
        queryParams: [...importedQueryParams, emptyQueryField],
        queryTrailingAmpersand: !!trailingAmpersand,
      });
    },
    []
  );

  return (
    <div className="min-h-0 min-w-0 flex-1 overflow-auto overscroll-none rounded-lg border border-border bg-surface">
      {/* 左右布局下面板较窄，放不下时换行，不压缩地址框。 */}
      <div className="flex flex-wrap gap-2 p-3">
        {isHttp && (
          <OptionSelect
            className="w-28 shrink-0"
            aria-label="请求方法"
            value={method}
            onChange={(value) => setMethod(value as HttpMethod)}
            options={METHOD_OPTIONS}
          />
        )}
        <Input
          className="min-w-[min(240px,100%)] flex-1"
          aria-label="请求地址"
          value={urlInputValue}
          onFocus={() => setUrlInputFocused(true)}
          onBlur={() => {
            setUrlInputFocused(false);
            setUrlInputValue(displayUrl);
          }}
          onChange={(e) => {
            const next = e.target.value;
            setUrlInputValue(next);
            handleUrlChange(next);
          }}
          placeholder={
            isHttp
              ? 'https://api.example.com/...'
              : isWs
                ? 'ws://localhost:8080'
                : 'https://api.example.com/events'
          }
        />
        <Input
          className="min-w-[100px] max-w-60 flex-[0_1_200px]"
          value={endpointRemark}
          onChange={(e) => setEndpointRemark(e.target.value)}
          placeholder="备注（可选，发送时作为接口标题）"
          aria-label="接口备注"
        />
        <Button
          variant="outline"
          size="compact"
          className="ml-auto shrink-0"
          title="粘贴 cURL 命令并填充当前请求"
          onClick={() => setCurlImportModalOpen(true)}
          aria-label="导入 cURL 命令"
        >
          导入 cURL
        </Button>
        <Button
          variant="outline"
          size="icon"
          className="shrink-0"
          title="根据当前请求生成 cURL 并复制（HTTP/SSE 可直接运行；WebSocket 为 wscat 示例注释）"
          onClick={() => void handleCopyCurl()}
          disabled={!url.trim()}
          aria-label={copyCurlHint ? '已复制 cURL' : '复制为 cURL 命令'}
        >
          {copyCurlHint ? <Check /> : <Copy />}
        </Button>
        <Button
          className="shrink-0"
          title={`${getSendButtonLabel()} (⌘↵ 或 Ctrl+↵)`}
          onClick={handleSend}
          disabled={!canCancel && !url.trim()}
        >
          {getSendButtonLabel()}
        </Button>
      </div>

      <Tabs value={activeTab} onValueChange={(value) => setActiveTab(value as typeof activeTab)}>
        <TabsList className="mx-3" aria-label="请求内容">
          <TabsTrigger value="params">Params</TabsTrigger>
          <TabsTrigger value="headers">Headers</TabsTrigger>
          {(isHttp || (isWs && wsConnected)) && (
            <TabsTrigger value="body">{isWs ? 'Messages' : 'Body'}</TabsTrigger>
          )}
        </TabsList>
        <TabsContent value="params" className={tabPanelClass}>
          <KeyValueTable
            rows={queryParams}
            addLabel="添加参数"
            onChange={(i, patch) => {
              const queryEdited = 'key' in patch || 'value' in patch;
              if (queryEdited || 'enabled' in patch) setQueryTrailingAmpersand(false);
              setQueryParams(patchAt<KeyValueField>(queryParams, i, queryEdited ? { ...patch, queryEmptyShowsEquals: undefined } : patch));
            }}
            onRemove={removeQueryParam}
            onAdd={addQueryParam}
          />
        </TabsContent>
        <TabsContent value="headers" className={tabPanelClass}>
          <KeyValueTable
            rows={headers}
            keyPlaceholder="Header"
            valuePlaceholder="Value"
            addLabel="添加 Header"
            onChange={(i, patch) => setHeaders(patchAt(headers, i, patch))}
            onRemove={removeHeader}
            onAdd={addHeader}
          />
        </TabsContent>
        <TabsContent value="body" className={tabPanelClass}>
          {isWs && wsConnected && onSendWsMessage && (
            <div className="flex gap-2">
              <Input
                placeholder="输入消息并发送"
                aria-label="WebSocket 消息"
                value={wsMessage}
                onChange={(e) => setWsMessage(e.target.value)}
                onKeyDown={(e) => {
                  if (workspaceActive && e.key === 'Enter' && !ignoreShortcut(e.nativeEvent) && !topDialog()) {
                    e.preventDefault();
                    sendWsMessage();
                  }
                }}
              />
              <Button onClick={sendWsMessage}>发送</Button>
            </div>
          )}
          {isHttp && (
            <>
              <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap gap-3 text-[13px]">
                  {BODY_TYPES.map((type) => (
                    <label key={type} className={radioLabelClass}>
                      <input
                        type="radio"
                        name="request-body-type"
                        checked={bodyType === type}
                        onChange={() => setBodyType(type)}
                      />
                      {type}
                    </label>
                  ))}
                </div>
                <Button
                  variant="outline"
                  size="compact-sm"
                  title="粘贴 a=1&b=1 或每行 key: value 格式并填充到 Body"
                  onClick={() => setBodyImportModalOpen(true)}
                >
                  导入
                </Button>
              </div>

              {(bodyType === 'form-data' || bodyType === 'x-www-form-urlencoded') && (
                <KeyValueTable
                  rows={bodyFormFields}
                  addLabel="添加字段"
                  onChange={(i, patch) =>
                    setBodyFormFields(patchAt<BodyFormField>(bodyFormFields, i, 'value' in patch ? { ...patch, type: 'text' } : patch))
                  }
                  onRemove={removeBodyFormField}
                  onAdd={addBodyFormField}
                  renderKeyExtra={bodyType === 'form-data' ? (field, i) => (
                    <RowToggle
                      label="值类型"
                      value={field.type === 'file' ? 'file' : 'text'}
                      options={FIELD_TYPES}
                      onChange={(type) => setBodyFormFields(patchAt<BodyFormField>(bodyFormFields, i, type === 'file'
                        ? { type, value: '', files: fieldFiles(field), filePath: undefined }
                        : { type, files: undefined, filePath: undefined }))}
                    />
                  ) : undefined}
                  renderValue={bodyType === 'form-data' ? (field, i) => field.type === 'file' ? (
                    <div
                      className="m-1.5 flex max-h-24 min-w-0 flex-1 cursor-pointer flex-wrap gap-1.5 overflow-y-auto overscroll-none rounded-sm p-1 ui-focus hover:bg-surface-muted"
                      onClick={(e) => setFileModal({ index: i, fields: bodyFormFields, trigger: e.currentTarget })}
                      role="button"
                      aria-haspopup="dialog"
                      tabIndex={0}
                      onKeyDown={(e) => {
                        if (e.target !== e.currentTarget || e.ctrlKey || e.metaKey || ignoreShortcut(e.nativeEvent)) return;
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          e.currentTarget.click();
                        }
                      }}
                    >
                      {fieldFiles(field).map((file, fi) => (
                        <span
                          key={fi}
                          className="inline-flex min-w-0 items-center gap-1 rounded-sm bg-accent pl-2 text-xs text-primary"
                        >
                          <span className="max-w-44 truncate" title={file.path}>{file.name}</span>
                          <button
                            type="button"
                            className={rowDangerActionClass}
                            title="删除"
                            aria-label={'删除 ' + file.name}
                            onClick={(e) => {
                              e.stopPropagation();
                              updateFieldFiles(i, field.key, files => files.filter(item => item.path !== file.path));
                            }}
                          >
                            <X />
                          </button>
                        </span>
                      ))}
                      {fieldFiles(field).length === 0 && (
                        <span className={mutedTextClass}>点击选择文件</span>
                      )}
                    </div>
                  ) : undefined : undefined}
                />
              )}
              {bodyType === 'form-data' && fileModal && fileField?.type === 'file' && (
                <FileSelectDialog
                  onClose={() => {
                    setFileModal(null);
                    if (workspaceActive) fileModal.trigger.focus();
                  }}
                  files={fieldFiles(fileField)}
                  onFilesChange={(update) => updateFieldFiles(fileModal.index, fileField.key, update)}
                  onSelectFromLocal={async () => {
                    const paths = await selectFiles(true);
                    if (!paths.length) return;
                    updateFieldFiles(fileModal.index, fileField.key, files => {
                      const byPath = new Map(files.map(file => [file.path, file]));
                      for (const path of paths) {
                        if (!byPath.has(path)) byPath.set(path, { path, name: path.replace(/^.*[/\\]/, '') });
                      }
                      return [...byPath.values()];
                    });
                  }}
                />
              )}

              {bodyType === 'raw' && (
                <>
                  <div className="mb-2 flex gap-4 text-[13px]">
                    {RAW_TYPES.map(({ value, label }) => (
                      <label key={value} className={radioLabelClass}>
                        <input
                          type="radio"
                          name="request-raw-type"
                          checked={rawType === value}
                          onChange={() => setRawType(value)}
                        />
                        {label}
                      </label>
                    ))}
                  </div>
                  <Textarea
                    className="font-mono text-[13px]"
                    aria-label="Raw Body"
                    value={body}
                    onChange={(e) => setBody(e.target.value)}
                    placeholder='{"key": "value"}'
                    rows={8}
                  />
                </>
              )}

              {bodyType === 'binary' && (
                <div className="flex gap-2">
                  <Input
                    placeholder="选择文件或输入路径"
                    aria-label="Body 文件路径"
                    value={binaryPath}
                    onChange={(e) => setBinaryPath(e.target.value)}
                  />
                  <Button
                    variant="outline"
                    className="shrink-0"
                    onClick={async () => {
                      const [path] = await selectFiles(false);
                      const current = useRequestStore.getState();
                      if (path && current.bodyType === 'binary' && current.binaryPath === binaryPath) {
                        current.setBinaryPath(path);
                      }
                    }}
                  >
                    选择文件
                  </Button>
                </div>
              )}
            </>
          )}
        </TabsContent>
      </Tabs>
      <PromptDialog
        open={bodyImportModalOpen}
        title="导入 Body"
        placeholder={'a=1&b=1\n或每行一个字段：\norder_tag: cart\nsample_goods[0][sku_id]: 100452'}
        confirmLabel="填充 Body"
        multiline
        onClose={() => setBodyImportModalOpen(false)}
        onConfirm={handleImportBody}
      />
      <PromptDialog
        open={curlImportModalOpen}
        title="导入 cURL 命令"
        placeholder="curl -X POST ..."
        confirmLabel="填充请求"
        multiline
        onClose={() => setCurlImportModalOpen(false)}
        onConfirm={handleImportCurl}
      />
    </div>
  );
}
