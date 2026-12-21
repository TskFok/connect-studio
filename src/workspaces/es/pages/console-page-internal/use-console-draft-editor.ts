import { useCallback, useEffect, useRef, useState } from "react";
import type { ConnectionProfile } from "../../types/connections";
import type { ConsoleDraft } from "../../types/requests";
import type { AppStateActions, AppStateView } from "../../providers/app-state";
import { DRAFT_SAVE_DEBOUNCE_MS } from "./helpers";

/**
 * 请求内容与名称的本地编辑缓冲：输入即时更新，防抖后写回草稿；切换请求或外部更新时同步，
 * 卸载或全局保存前强制落盘。
 */
export function useConsoleDraftEditor({
  activeConnection,
  selectedConnection,
  activeDraftState,
  draftKey,
  updateDraft,
  registerPendingDraftFlush,
}: {
  activeConnection: AppStateView["currentConnection"];
  selectedConnection: ConnectionProfile;
  activeDraftState: ConsoleDraft;
  draftKey: string;
  updateDraft: AppStateActions["updateDraft"];
  registerPendingDraftFlush: AppStateActions["registerPendingDraftFlush"];
}) {
  const [editorContent, setEditorContent] = useState(activeDraftState.content);
  const [draftName, setDraftName] = useState(activeDraftState.name);
  const draftNameRef = useRef(activeDraftState.name);
  const latestDraftNameRef = useRef(activeDraftState.name);
  const lastFlushedNameRef = useRef(activeDraftState.name);
  const draftNameTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const editorContentRef = useRef(activeDraftState.content);
  const latestDraftContentRef = useRef(activeDraftState.content);
  const lastFlushedContentRef = useRef(activeDraftState.content);
  const lastDraftKeyRef = useRef(draftKey);
  const draftSaveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearDraftSaveTimer = useCallback(() => {
    if (!draftSaveTimerRef.current) {
      return;
    }

    clearTimeout(draftSaveTimerRef.current);
    draftSaveTimerRef.current = null;
  }, []);

  const clearDraftNameTimer = useCallback(() => {
    if (draftNameTimerRef.current !== null) {
      clearTimeout(draftNameTimerRef.current);
      draftNameTimerRef.current = null;
    }
  }, []);

  const flushDraftName = useCallback(() => {
    if (!activeConnection) return;
    clearDraftNameTimer();
    const nextName = draftNameRef.current;
    if (nextName === latestDraftNameRef.current) return;
    lastFlushedNameRef.current = nextName;
    latestDraftNameRef.current = nextName;
    updateDraft(selectedConnection.id, (currentDraftState) => ({ ...currentDraftState, name: nextName }));
  }, [activeConnection, clearDraftNameTimer, selectedConnection.id, updateDraft]);

  const updateDraftName = useCallback((value: string) => {
    draftNameRef.current = value;
    setDraftName(value);
    clearDraftNameTimer();
    draftNameTimerRef.current = setTimeout(flushDraftName, 300);
  }, [clearDraftNameTimer, flushDraftName]);

  const flushEditorContent = useCallback(() => {
    if (!activeConnection) {
      return;
    }
    clearDraftSaveTimer();
    const nextContent = editorContentRef.current;
    if (nextContent === latestDraftContentRef.current) {
      return;
    }

    lastFlushedContentRef.current = nextContent;
    latestDraftContentRef.current = nextContent;
    updateDraft(selectedConnection.id, (currentDraftState) => ({
      ...currentDraftState,
      content: nextContent,
    }));
  }, [activeConnection, clearDraftSaveTimer, selectedConnection.id, updateDraft]);

  const updateEditorContent = useCallback(
    (value: string) => {
      editorContentRef.current = value;
      setEditorContent(value);
      clearDraftSaveTimer();
      draftSaveTimerRef.current = setTimeout(() => {
        flushEditorContent();
      }, DRAFT_SAVE_DEBOUNCE_MS);
    },
    [clearDraftSaveTimer, flushEditorContent],
  );
  const flushEditorContentRef = useRef(flushEditorContent);
  const flushDraftNameRef = useRef(flushDraftName);

  useEffect(() => {
    flushEditorContentRef.current = flushEditorContent;
    flushDraftNameRef.current = flushDraftName;
  }, [flushDraftName, flushEditorContent]);

  useEffect(() => registerPendingDraftFlush(() => {
    flushEditorContentRef.current();
    flushDraftNameRef.current();
  }), [registerPendingDraftFlush]);

  useEffect(() => {
    latestDraftContentRef.current = activeDraftState.content;
  }, [activeDraftState.content]);

  useEffect(() => {
    if (lastDraftKeyRef.current !== draftKey) {
      clearDraftSaveTimer();
      clearDraftNameTimer();
      lastDraftKeyRef.current = draftKey;
      lastFlushedNameRef.current = activeDraftState.name;
      latestDraftNameRef.current = activeDraftState.name;
      draftNameRef.current = activeDraftState.name;
      setDraftName(activeDraftState.name);
      lastFlushedContentRef.current = activeDraftState.content;
      latestDraftContentRef.current = activeDraftState.content;
      editorContentRef.current = activeDraftState.content;
      setEditorContent(activeDraftState.content);
      return;
    }

    latestDraftNameRef.current = activeDraftState.name;
    if (activeDraftState.name !== lastFlushedNameRef.current && activeDraftState.name !== draftNameRef.current) {
      clearDraftNameTimer();
      lastFlushedNameRef.current = activeDraftState.name;
      draftNameRef.current = activeDraftState.name;
      setDraftName(activeDraftState.name);
    }

    if (
      activeDraftState.content !== lastFlushedContentRef.current &&
      activeDraftState.content !== editorContentRef.current
    ) {
      clearDraftSaveTimer();
      lastFlushedContentRef.current = activeDraftState.content;
      latestDraftContentRef.current = activeDraftState.content;
      editorContentRef.current = activeDraftState.content;
      setEditorContent(activeDraftState.content);
    }
  }, [activeDraftState.content, activeDraftState.name, clearDraftNameTimer, clearDraftSaveTimer, draftKey]);

  useEffect(() => () => {
    flushEditorContentRef.current();
    flushDraftNameRef.current();
  }, []);

  /** 用新内容整体替换编辑器（格式化、应用模板/建议/生成结果），立即写回草稿。 */
  function replaceEditorContent(content: string, updater?: (draft: ConsoleDraft) => ConsoleDraft) {
    editorContentRef.current = content;
    setEditorContent(content);
    lastFlushedContentRef.current = content;
    latestDraftContentRef.current = content;
    clearDraftSaveTimer();
    updateDraft(selectedConnection.id, updater ?? ((currentDraftState) => ({ ...currentDraftState, content })));
  }

  return {
    editorContent,
    editorContentRef,
    draftName,
    draftNameRef,
    updateEditorContent,
    updateDraftName,
    flushEditorContent,
    flushDraftName,
    replaceEditorContent,
  };
}
