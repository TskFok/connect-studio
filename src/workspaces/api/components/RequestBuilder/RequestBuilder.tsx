import { ignoreShortcut, topDialog } from '../../hooks/useEscapeToClose';
import { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import { message, open } from '@tauri-apps/plugin-dialog';
import { useResponseStore } from '../../stores/responseStore';
import { useRequestStore } from '../../stores/requestStore';
import type { BodyFormField, BodyFormFile, HttpMethod, BodyType } from '../../types';
import { FileSelectModal } from '../FileSelectModal/FileSelectModal';
import { FastTooltip } from '../FastTooltip/FastTooltip';
import { Modal } from '../Modal/Modal';
import { EMPTY_BODY_FORM_FIELD, parseBodyFormInput } from '../../lib/bodyForm';
import { buildDisplayUrlFromQueryFields, parseUrlToBaseAndParams } from '../../lib/http';
import { buildCurlCommandFromRequest } from '../../lib/buildCurlCommand';
import { parseCurlCommand } from '../../lib/parseCurlCommand';

const METHODS: HttpMethod[] = [
  'GET',
  'POST',
  'PUT',
  'PATCH',
  'DELETE',
  'HEAD',
  'OPTIONS',
];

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
    const selected: string | string[] | null = await open({ multiple, directory: false });
    return (Array.isArray(selected) ? selected : [selected]).filter((path): path is string => !!path);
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

function IconCopyCurl() {
  return (
    <svg
      className="request-copy-curl-icon-svg"
      width={18}
      height={18}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <rect x="9" y="9" width="13" height="13" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  );
}

function IconCopyCurlDone() {
  return (
    <svg
      className="request-copy-curl-icon-svg"
      width={18}
      height={18}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2.25}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <path d="M20 6 9 17l-5-5" />
    </svg>
  );
}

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
    <div className="request-builder">
      <div className="request-bar">
        <div className="url-row">
          {isHttp && (
            <select
              value={method}
              onChange={(e) => setMethod(e.target.value as HttpMethod)}
              className="method-select"
            >
              {METHODS.map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
          )}
          <input
            type="text"
            autoCapitalize="off"
            autoCorrect="off"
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
            className="url-input"
          />
          <input
            type="text"
            autoCapitalize="off"
            autoCorrect="off"
            value={endpointRemark}
            onChange={(e) => setEndpointRemark(e.target.value)}
            placeholder="备注（可选，发送时作为接口标题）"
            className="request-remark-input"
            aria-label="接口备注"
          />
          <FastTooltip label="粘贴 cURL 命令并填充当前请求">
            <button
              type="button"
              className="request-import-curl-btn"
              onClick={() => setCurlImportModalOpen(true)}
              aria-label="导入 cURL 命令"
            >
              导入 cURL
            </button>
          </FastTooltip>
          <FastTooltip label="根据当前请求生成 cURL 并复制（HTTP/SSE 可直接运行；WebSocket 为 wscat 示例注释）">
            <button
              type="button"
              className="request-copy-curl-btn"
              onClick={() => void handleCopyCurl()}
              disabled={!url.trim()}
              aria-label={copyCurlHint ? '已复制 cURL' : '复制为 cURL 命令'}
            >
              {copyCurlHint ? <IconCopyCurlDone /> : <IconCopyCurl />}
            </button>
          </FastTooltip>
          <FastTooltip label={`${getSendButtonLabel()} (⌘↵ 或 Ctrl+↵)`}>
            <button type="button" className="send-btn" onClick={handleSend} disabled={!canCancel && !url.trim()}>
              {getSendButtonLabel()}
            </button>
          </FastTooltip>
        </div>
      </div>

      <div className="request-tabs">
        <button
          type="button"
          className={activeTab === 'params' ? 'active' : ''}
          onClick={() => setActiveTab('params')}
        >
          Params
        </button>
        <button
          type="button"
          className={activeTab === 'headers' ? 'active' : ''}
          onClick={() => setActiveTab('headers')}
        >
          Headers
        </button>
        {(isHttp || (isWs && wsConnected)) && (
          <button
            type="button"
            className={activeTab === 'body' ? 'active' : ''}
            onClick={() => setActiveTab('body')}
          >
            {isWs ? 'Messages' : 'Body'}
          </button>
        )}
      </div>

      <div className="request-panel">
        {activeTab === 'params' && (
          <div className="params-editor">
            <div className="form-fields-table">
              <div className="form-fields-header">
                <span className="col-checkbox" />
                <span className="col-key">key</span>
                <span className="col-value">value</span>
                <span className="col-desc">description</span>
                <span className="col-actions" />
              </div>
              {queryParams.map((p, i) => (
                <div key={i} className="form-field-row">
                  <label className="col-checkbox col-checkbox-label">
                    <input
                      type="checkbox"
                      checked={p.enabled !== false}
                      onChange={(e) => {
                        const next = [...queryParams];
                        next[i] = { ...next[i], enabled: e.target.checked };
                        setQueryTrailingAmpersand(false);
                        setQueryParams(next);
                      }}
                    />
                  </label>
                  <div className="col-key">
                    <input
                      className="col-key-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="key"
                      value={p.key}
                      onChange={(e) => {
                        const next = [...queryParams];
                        next[i] = { ...next[i], key: e.target.value, queryEmptyShowsEquals: undefined };
                        setQueryTrailingAmpersand(false);
                        setQueryParams(next);
                      }}
                    />
                  </div>
                  <div className="col-value">
                    <input
                      className="col-value-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="value"
                      value={p.value}
                      onChange={(e) => {
                        const next = [...queryParams];
                        next[i] = { ...next[i], value: e.target.value, queryEmptyShowsEquals: undefined };
                        setQueryTrailingAmpersand(false);
                        setQueryParams(next);
                      }}
                    />
                  </div>
                  <div className="col-desc">
                    <input
                      className="col-desc-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="描述（不参与请求）"
                      value={p.description}
                      onChange={(e) => {
                        const next = [...queryParams];
                        next[i] = { ...next[i], description: e.target.value };
                        setQueryParams(next);
                      }}
                    />
                  </div>
                <div className="col-actions">
                  <FastTooltip label="删除">
                    <button type="button" className="remove-btn" onClick={() => removeQueryParam(i)}>
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                        <path d="M3 6h18M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2" />
                        <path d="M10 11v6M14 11v6" strokeLinecap="round" />
                      </svg>
                    </button>
                  </FastTooltip>
                </div>
              </div>
            ))}
            </div>
            <button type="button" className="form-add-btn" onClick={addQueryParam}>
              + 添加参数
            </button>
          </div>
        )}
        {activeTab === 'headers' && (
          <div className="headers-editor">
            <div className="form-fields-table">
              <div className="form-fields-header">
                <span className="col-checkbox" />
                <span className="col-key">key</span>
                <span className="col-value">value</span>
                <span className="col-desc">description</span>
                <span className="col-actions" />
              </div>
              {headers.map((h, i) => (
                <div key={i} className="form-field-row">
                  <label className="col-checkbox col-checkbox-label">
                    <input
                      type="checkbox"
                      checked={h.enabled !== false}
                      onChange={(e) => {
                        const next = [...headers];
                        next[i] = { ...next[i], enabled: e.target.checked };
                        setHeaders(next);
                      }}
                    />
                  </label>
                  <div className="col-key">
                    <input
                      className="col-key-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="Header"
                      value={h.key}
                      onChange={(e) => {
                        const next = [...headers];
                        next[i] = { ...next[i], key: e.target.value };
                        setHeaders(next);
                      }}
                    />
                  </div>
                  <div className="col-value">
                    <input
                      className="col-value-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="Value"
                      value={h.value}
                      onChange={(e) => {
                        const next = [...headers];
                        next[i] = { ...next[i], value: e.target.value };
                        setHeaders(next);
                      }}
                    />
                  </div>
                  <div className="col-desc">
                    <input
                      className="col-desc-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="描述（不参与请求）"
                      value={h.description}
                      onChange={(e) => {
                        const next = [...headers];
                        next[i] = { ...next[i], description: e.target.value };
                        setHeaders(next);
                      }}
                    />
                  </div>
                <div className="col-actions">
                  <FastTooltip label="删除">
                    <button type="button" className="remove-btn" onClick={() => removeHeader(i)}>
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                        <path d="M3 6h18M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2" />
                        <path d="M10 11v6M14 11v6" strokeLinecap="round" />
                      </svg>
                    </button>
                  </FastTooltip>
                </div>
              </div>
            ))}
            </div>
            <button type="button" className="form-add-btn" onClick={addHeader}>
              + 添加 Header
            </button>
          </div>
        )}
        {activeTab === 'body' && isWs && wsConnected && onSendWsMessage && (
          <div className="ws-send">
            <input
              type="text"
              autoCapitalize="off"
              autoCorrect="off"
              placeholder="输入消息并发送"
              value={wsMessage}
              onChange={(e) => setWsMessage(e.target.value)}
              onKeyDown={(e) => {
                if (workspaceActive && e.key === 'Enter' && !ignoreShortcut(e.nativeEvent) && !topDialog()) {
                  e.preventDefault();
                  onSendWsMessage(wsMessage);
                  setWsMessage('');
                }
              }}
            />
            <button
              type="button"
              onClick={() => {
                onSendWsMessage(wsMessage);
                setWsMessage('');
              }}
            >
              发送
            </button>
          </div>
        )}
        {activeTab === 'body' && isHttp && (
          <div className="body-editor">
            <div className="body-editor-toolbar">
              <div className="body-type-select">
                {(['form-data', 'x-www-form-urlencoded', 'raw', 'binary'] as BodyType[]).map((t) => (
                  <label key={t}>
                    <input
                      type="radio"
                      checked={bodyType === t}
                      onChange={() => setBodyType(t)}
                    />
                    {t === 'form-data' && 'form-data'}
                    {t === 'x-www-form-urlencoded' && 'x-www-form-urlencoded'}
                    {t === 'raw' && 'raw'}
                    {t === 'binary' && 'binary'}
                  </label>
                ))}
              </div>
              <FastTooltip label="粘贴 a=1&b=1 或每行 key: value 格式并填充到 Body">
                <button
                  type="button"
                  className="body-import-btn"
                  onClick={() => setBodyImportModalOpen(true)}
                >
                  导入
                </button>
              </FastTooltip>
            </div>

            {(bodyType === 'form-data' || bodyType === 'x-www-form-urlencoded') && (
              <div className="body-form-fields">
                <div className="form-fields-table">
                  <div className="form-fields-header">
                    <span className="col-checkbox" />
                    <span className="col-key">key</span>
                    <span className="col-value">value</span>
                    <span className="col-desc">description</span>
                    <span className="col-actions" />
                  </div>
                  {bodyFormFields.map((f, i) => (
                    <div key={i} className="form-field-row">
                      <label className="col-checkbox col-checkbox-label">
                        <input
                          type="checkbox"
                          checked={f.enabled !== false}
                          onChange={(e) => {
                            const next = [...bodyFormFields];
                            next[i] = { ...next[i], enabled: e.target.checked };
                            setBodyFormFields(next);
                          }}
                        />
                      </label>
                    <div className={`col-key ${bodyType === 'form-data' ? 'col-key-with-type' : 'col-key-simple'}`}>
                      <input
                        className="col-key-input"
                        autoCapitalize="off"
                        autoCorrect="off"
                        placeholder="key"
                        value={f.key}
                        onChange={(e) => {
                          const next = [...bodyFormFields];
                          next[i] = { ...next[i], key: e.target.value };
                          setBodyFormFields(next);
                        }}
                      />
                      {bodyType === 'form-data' && (
                        <div className="value-type-toggle" role="group" aria-label="值类型">
                          <button
                            type="button"
                            className={`value-type-btn ${f.type !== 'file' ? 'active' : ''}`}
                            onClick={() => {
                              const next = [...bodyFormFields];
                              next[i] = { ...next[i], type: 'text' as const, value: next[i].value, files: undefined, filePath: undefined };
                              setBodyFormFields(next);
                            }}
                          >
                            Text
                          </button>
                          <button
                            type="button"
                            className={`value-type-btn ${f.type === 'file' ? 'active' : ''}`}
                            onClick={() => {
                              const next = [...bodyFormFields];
                              next[i] = { ...next[i], type: 'file' as const, value: '', files: fieldFiles(f), filePath: undefined };
                              setBodyFormFields(next);
                            }}
                          >
                            File
                          </button>
                        </div>
                      )}
                    </div>
                    <div className="col-value form-value-cell">
                      {bodyType === 'form-data' && f.type === 'file' ? (
                        <div
                          className="file-list-wrap file-value-trigger"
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
                          <div className="file-list">
                            {fieldFiles(f).map((file, fi) => (
                              <div key={fi} className="file-item">
                                <FastTooltip label={file.path}>
                                  <span className="file-item-name">{file.name}</span>
                                </FastTooltip>
                                <FastTooltip label="删除">
                                  <button
                                    type="button"
                                    className="file-item-remove"
                                    aria-label={'删除 ' + file.name}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      updateFieldFiles(i, f.key, files => files.filter(item => item.path !== file.path));
                                    }}
                                  >
                                    ×
                                  </button>
                                </FastTooltip>
                              </div>
                            ))}
                            {(!f.files || f.files.length === 0) && !f.filePath && (
                              <span className="file-empty">点击选择文件</span>
                            )}
                          </div>
                        </div>
                      ) : (
                        <input
                          className="col-value-input"
                          autoCapitalize="off"
                          autoCorrect="off"
                          placeholder="value"
                          value={f.value}
                          onChange={(e) => {
                            const next = [...bodyFormFields];
                            next[i] = { ...next[i], value: e.target.value, type: 'text' as const };
                            setBodyFormFields(next);
                          }}
                        />
                      )}
                    </div>
                    <input
                      className="col-desc col-desc-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      placeholder="描述（不参与请求）"
                      value={f.description}
                      onChange={(e) => {
                        const next = [...bodyFormFields];
                        next[i] = { ...next[i], description: e.target.value };
                        setBodyFormFields(next);
                      }}
                    />
                    <div className="col-actions">
                      <FastTooltip label="删除">
                        <button type="button" className="remove-btn" onClick={() => removeBodyFormField(i)}>
                          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                            <path d="M3 6h18M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2" />
                            <path d="M10 11v6M14 11v6" strokeLinecap="round" />
                          </svg>
                        </button>
                      </FastTooltip>
                    </div>
                  </div>
                ))}
                </div>
                <button type="button" className="form-add-btn" onClick={addBodyFormField}>
                  + 添加字段
                </button>
                {bodyType === 'form-data' && fileModal && fileField?.type === 'file' && (
                  <FileSelectModal
                    workspaceActive={workspaceActive}
                    open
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
              </div>
            )}

            {bodyType === 'raw' && (
              <>
                <div className="raw-type-select">
                  <label>
                    <input
                      type="radio"
                      checked={rawType === 'json'}
                      onChange={() => setRawType('json')}
                    />
                    JSON
                  </label>
                  <label>
                    <input
                      type="radio"
                      checked={rawType === 'text'}
                      onChange={() => setRawType('text')}
                    />
                    Text
                  </label>
                  <label>
                    <input
                      type="radio"
                      checked={rawType === 'xml'}
                      onChange={() => setRawType('xml')}
                    />
                    XML
                  </label>
                </div>
                <textarea
                  autoCapitalize="off"
                  autoCorrect="off"
                  spellCheck={false}
                  value={body}
                  onChange={(e) => setBody(e.target.value)}
                  placeholder='{"key": "value"}'
                  rows={8}
                />
              </>
            )}

            {bodyType === 'binary' && (
              <div className="binary-select">
                <input
                  type="text"
                  className="binary-path-input"
                  autoCapitalize="off"
                  autoCorrect="off"
                  placeholder="选择文件或输入路径"
                  value={binaryPath}
                  onChange={(e) => setBinaryPath(e.target.value)}
                />
                <button
                  type="button"
                  className="file-select-btn"
                  onClick={async () => {
                    const [path] = await selectFiles(false);
                    const current = useRequestStore.getState();
                    if (path && current.bodyType === 'binary' && current.binaryPath === binaryPath) {
                      current.setBinaryPath(path);
                    }
                  }}
                >
                  选择文件
                </button>
              </div>
            )}
          </div>
        )}
      </div>
      <Modal
        workspaceActive={workspaceActive}
        open={bodyImportModalOpen}
        title="导入 Body"
        placeholder={'a=1&b=1\n或每行一个字段：\norder_tag: cart\nsample_goods[0][sku_id]: 100452'}
        confirmLabel="填充 Body"
        multiline
        onClose={() => setBodyImportModalOpen(false)}
        onConfirm={handleImportBody}
      />
      <Modal
        workspaceActive={workspaceActive}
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
