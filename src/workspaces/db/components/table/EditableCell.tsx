import { memo, useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { cellText } from "../../utils/cellText";
import { readSafeInputValue } from "../../../../utils/safeInput";
import {
  cellEditText,
  getCellDisplayPreview,
  isLongFieldValue,
  normalizeValue,
} from "./tableDataUtils";
import { TAB_NAVIGATE_EDIT } from "./tableDataEditEvents";
import { TemporalInput } from "./TemporalInput";
import type { TemporalKind } from "../../utils/temporalValue";
import { isDeferredField } from "./deferredFields";

export interface EditableCellProps {
  value: unknown;
  pendingValue: unknown;
  hasPending: boolean;
  onEdit: (newValue: unknown, originalValue?: unknown) => void;
  /** 延迟字段双击后读取完整值；普通字段不会调用。 */
  loadFullValue?: () => Promise<unknown>;
  /** 编辑期间保护当前结果，返回幂等释放函数。 */
  acquireEditLease?: () => () => void;
  /** 仅用于显示层覆盖文本，不影响编辑原始值 */
  displayText?: string;
  cellKey?: string;
  onTabNavigate?: (cellKey: string, direction: "next" | "prev") => void;
  /** 弹窗标题中展示的字段名 */
  fieldLabel?: string;
  /** 为 true 时禁止进入行内/弹窗编辑（如连接级只读） */
  readOnly?: boolean;
  /** 只读时的悬停说明，默认说明连接为只读。 */
  readOnlyReason?: string;
  /** varchar/text 等：避免纯数字被归一成 Number 后经 JSON 精度丢失 */
  forceStringSemantics?: boolean;
  temporalKind?: TemporalKind | null;
}

/** 可编辑单元格，编辑后由父组件集中管理待提交状态。 */
export function EditableCell({
  value,
  pendingValue,
  hasPending,
  onEdit,
  displayText,
  cellKey,
  onTabNavigate,
  fieldLabel,
  readOnly = false,
  readOnlyReason = "当前为只读连接，无法编辑单元格",
  forceStringSemantics = false,
  temporalKind = null,
  loadFullValue,
  acquireEditLease,
}: EditableCellProps) {
  const editLeaseRef = useRef<(() => void) | null>(null);
  const releaseEditLease = useCallback(() => {
    const release = editLeaseRef.current;
    editLeaseRef.current = null;
    release?.();
  }, []);
  const [editing, setEditing] = useState(false);
  /** 弹窗打开时的挂载位置，关闭时为 null。 */
  const [modalHost, setModalHost] = useState<Element | null>(null);
  const [inputValue, setInputValue] = useState("");
  const [deferredLoadState, setDeferredLoadState] = useState<
    "idle" | "loading" | "loaded" | "error"
  >("idle");
  const [deferredLoadError, setDeferredLoadError] = useState("");
  const cellRef = useRef<HTMLDivElement>(null);
  const tabMovingRef = useRef(false);
  const startEditRef = useRef<() => void>(() => {});
  const activeEditRef = useRef(false);
  const activeEditSessionRef = useRef<{
    value: unknown;
    /** 打开编辑时展示的值（可能是待提交值）及其文本，文本未改变时沿用该值。 */
    initialValue: unknown;
    initialText: string;
    forceStringSemantics: boolean;
    temporalKind: TemporalKind | null;
    onEdit: (newValue: unknown, originalValue?: unknown) => void;
    deferred: boolean;
  } | null>(null);
  const latestInputValueRef = useRef("");
  const latestValueRef = useRef(value);
  const latestForceStringSemanticsRef = useRef(forceStringSemantics);
  const latestPendingValueRef = useRef(pendingValue);
  const latestHasPendingRef = useRef(hasPending);
  const latestCellKeyRef = useRef(cellKey);
  const mountedRef = useRef(true);
  const deferredModalActiveRef = useRef(false);
  const deferredRequestGenerationRef = useRef(0);
  const deferredRequestRef = useRef<{
    value: unknown;
    cellKey: string | undefined;
    promise: Promise<unknown>;
  } | null>(null);
  const deferredCacheRef = useRef<{
    value: unknown;
    cellKey: string | undefined;
    fullValue: unknown;
  } | null>(null);
  const deferredEnabled = Boolean(loadFullValue);
  const previousIdentityRef = useRef({ value, cellKey, deferredEnabled });

  const displayValue = hasPending ? pendingValue : value;
  const deferredDisplayValue =
    loadFullValue && isDeferredField(displayValue) ? displayValue : null;
  const deferredValue = loadFullValue && isDeferredField(value) ? value : null;
  const deferredViewOnly = Boolean(
    deferredValue && (readOnly || deferredValue.kind === "binary")
  );
  const renderedText = deferredDisplayValue
    ? getCellDisplayPreview(displayText ?? deferredDisplayValue.preview)
    : getCellDisplayPreview(displayText ?? cellText(displayValue));
  latestValueRef.current = value;
  latestForceStringSemanticsRef.current = forceStringSemantics;
  latestPendingValueRef.current = pendingValue;
  latestHasPendingRef.current = hasPending;
  latestCellKeyRef.current = cellKey;

  const commitInputValue = (text: string) => {
    const session = activeEditSessionRef.current;
    const isTemporal = Boolean(session?.temporalKind ?? temporalKind);
    const originalValue = session ? session.value : latestValueRef.current;
    const newVal =
      session && text === session.initialText
        ? session.initialValue
        : isTemporal && text === ""
          ? null
          : normalizeValue(text, originalValue, {
              forceString:
                isTemporal ||
                (session?.forceStringSemantics ??
                  latestForceStringSemanticsRef.current),
            });
    const editHandler = session?.onEdit ?? onEdit;
    if (session?.deferred) {
      editHandler(newVal, originalValue);
    } else {
      editHandler(newVal);
    }
  };

  const openLoadedDeferredValue = (fullValue: unknown) => {
    const textValue = latestHasPendingRef.current
      ? latestPendingValueRef.current
      : fullValue;
    const text = cellEditText(textValue);
    activeEditRef.current = !deferredViewOnly;
    activeEditSessionRef.current = {
      value: fullValue,
      initialValue: textValue,
      initialText: text,
      forceStringSemantics,
      temporalKind,
      onEdit,
      deferred: true,
    };
    latestInputValueRef.current = text;
    setInputValue(text);
    setDeferredLoadState("loaded");
  };

  const loadDeferredValue = () => {
    if (!deferredValue || !deferredModalActiveRef.current) return;
    const cached = deferredCacheRef.current;
    if (
      cached?.value === deferredValue &&
      cached.cellKey === latestCellKeyRef.current
    ) {
      openLoadedDeferredValue(cached.fullValue);
      return;
    }
    const pendingRequest = deferredRequestRef.current;
    if (
      pendingRequest?.value === deferredValue &&
      pendingRequest.cellKey === latestCellKeyRef.current
    ) {
      return;
    }

    setDeferredLoadError("");
    setDeferredLoadState("loading");
    activeEditRef.current = false;
    activeEditSessionRef.current = null;
    const generation = ++deferredRequestGenerationRef.current;
    const requestedValue = deferredValue;
    const requestedCellKey = latestCellKeyRef.current;
    let promise: Promise<unknown>;
    try {
      promise = loadFullValue
        ? loadFullValue()
        : Promise.reject(new Error("当前单元格无法加载完整值"));
    } catch (error) {
      promise = Promise.reject(error);
    }
    deferredRequestRef.current = {
      value: requestedValue,
      cellKey: requestedCellKey,
      promise,
    };
    void promise.then(
      (fullValue) => {
        if (
          !mountedRef.current ||
          !deferredModalActiveRef.current ||
          deferredRequestGenerationRef.current !== generation ||
          latestValueRef.current !== requestedValue ||
          latestCellKeyRef.current !== requestedCellKey
        ) {
          return;
        }
        deferredRequestRef.current = null;
        deferredCacheRef.current = {
          value: requestedValue,
          cellKey: requestedCellKey,
          fullValue,
        };
        openLoadedDeferredValue(fullValue);
      },
      (error: unknown) => {
        if (
          !mountedRef.current ||
          !deferredModalActiveRef.current ||
          deferredRequestGenerationRef.current !== generation ||
          latestValueRef.current !== requestedValue ||
          latestCellKeyRef.current !== requestedCellKey
        ) {
          return;
        }
        deferredRequestRef.current = null;
        setDeferredLoadError(
          error instanceof Error ? error.message : String(error)
        );
        setDeferredLoadState("error");
      }
    );
  };

  // 弹窗不能留在单元格内：会继承不换行、禁止选中等样式，在弹窗上滚动还可能带动
  // 表格，使所在行被虚拟滚动卸载。挂到数据面板上，仍随面板一起显隐。
  const openModal = () =>
    setModalHost(
      cellRef.current?.closest("[data-cell-dialog-host]") ?? document.body
    );

  const startDeferredEdit = () => {
    if (!deferredValue) return;
    editLeaseRef.current ??= acquireEditLease?.() ?? null;
    deferredModalActiveRef.current = true;
    openModal();
    loadDeferredValue();
  };

  const startEdit = () => {
    if (deferredValue) {
      startDeferredEdit();
      return;
    }
    if (readOnly) return;
    editLeaseRef.current ??= acquireEditLease?.() ?? null;
    const text = cellEditText(displayValue);
    activeEditRef.current = true;
    activeEditSessionRef.current = {
      value,
      initialValue: displayValue,
      initialText: text,
      forceStringSemantics,
      temporalKind,
      onEdit,
      deferred: false,
    };
    latestInputValueRef.current = text;
    setInputValue(text);
    if (temporalKind || isLongFieldValue(displayValue)) {
      openModal();
    } else {
      setEditing(true);
    }
  };

  startEditRef.current = startEdit;

  useEffect(() => {
    if (!cellKey) return;
    const handler = (e: Event) => {
      const detail = (e as CustomEvent<string>).detail;
      if (detail === cellKey) startEditRef.current();
    };
    document.addEventListener(TAB_NAVIGATE_EDIT, handler);
    return () => document.removeEventListener(TAB_NAVIGATE_EDIT, handler);
  }, [cellKey]);

  useEffect(() => {
    const previous = previousIdentityRef.current;
    previousIdentityRef.current = { value, cellKey, deferredEnabled };
    if (
      previous.value === value &&
      previous.cellKey === cellKey &&
      previous.deferredEnabled === deferredEnabled
    ) {
      return;
    }
    const previousWasDeferred =
      previous.deferredEnabled && isDeferredField(previous.value);
    if (!previousWasDeferred && !deferredValue) return;
    deferredRequestGenerationRef.current += 1;
    deferredRequestRef.current = null;
    deferredCacheRef.current = null;
    deferredModalActiveRef.current = false;
    activeEditRef.current = false;
    activeEditSessionRef.current = null;
    setDeferredLoadState("idle");
    setDeferredLoadError("");
    setModalHost(null);
    setEditing(false);
    releaseEditLease();
  }, [cellKey, deferredEnabled, deferredValue, value, releaseEditLease]);

  const finishEdit = () => {
    activeEditRef.current = false;
    setEditing(false);
    try {
      commitInputValue(latestInputValueRef.current);
    } finally {
      activeEditSessionRef.current = null;
      releaseEditLease();
    }
  };

  const cancel = () => {
    activeEditRef.current = false;
    activeEditSessionRef.current = null;
    setEditing(false);
    releaseEditLease();
  };

  const handleBlur = () => {
    if (tabMovingRef.current) {
      tabMovingRef.current = false;
      return;
    }
    finishEdit();
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    // 按键属于输入法：WebKit 用 Enter 上屏时 isComposing 已为 false，只能靠 229 识别。
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter") {
      finishEdit();
      return;
    }
    if (e.key === "Escape") {
      cancel();
      return;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      e.stopPropagation();
      tabMovingRef.current = true;
      finishEdit();
      if (cellKey && onTabNavigate) {
        onTabNavigate(cellKey, e.shiftKey ? "prev" : "next");
      }
    }
  };

  const finishModalEdit = () => {
    if (deferredValue && (deferredLoadState !== "loaded" || deferredViewOnly)) {
      return;
    }
    activeEditRef.current = false;
    deferredModalActiveRef.current = false;
    setModalHost(null);
    try {
      commitInputValue(latestInputValueRef.current);
    } finally {
      activeEditSessionRef.current = null;
      releaseEditLease();
    }
  };

  const cancelModal = () => {
    activeEditRef.current = false;
    activeEditSessionRef.current = null;
    deferredModalActiveRef.current = false;
    deferredRequestGenerationRef.current += 1;
    deferredRequestRef.current = null;
    setModalHost(null);
    releaseEditLease();
  };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      deferredModalActiveRef.current = false;
      deferredRequestGenerationRef.current += 1;
      deferredRequestRef.current = null;
      try {
        if (!activeEditRef.current) return;
        activeEditRef.current = false;
        if (activeEditSessionRef.current?.deferred) {
          activeEditSessionRef.current = null;
          return;
        }
        commitInputValue(latestInputValueRef.current);
        activeEditSessionRef.current = null;
      } finally {
        releaseEditLease();
      }
    };
    // commitInputValue intentionally reads refs so the unmount cleanup can stay stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const cellWrap = (
    <div
      ref={cellRef}
      onDoubleClick={readOnly && !deferredValue ? undefined : startEdit}
      data-cell-key={cellKey}
      style={{
        cursor: readOnly && !deferredValue ? "default" : "text",
        minHeight: 22,
        padding: "0 4px",
        borderRadius: 2,
        backgroundColor: hasPending ? "var(--warn-soft)" : undefined,
      }}
      title={
        deferredValue
          ? deferredViewOnly
            ? "双击加载完整值并查看"
            : "双击加载完整值并编辑"
          : readOnly
            ? readOnlyReason
            : "双击编辑"
      }
    >
      {displayValue === null ? (
        <span
          style={{
            fontSize: 12,
            color: hasPending ? "var(--warn)" : "var(--text-secondary)",
            fontStyle: "italic",
          }}
        >
          NULL
        </span>
      ) : (
        <span
          style={{
            fontSize: 12,
            color: hasPending ? "var(--warn)" : undefined,
            overflow: "hidden",
            textOverflow: "ellipsis",
            display: "block",
          }}
        >
          {renderedText}
          {deferredDisplayValue ? (
            <small
              style={{
                marginLeft: 6,
                color: "var(--text-secondary)",
                fontStyle: "italic",
              }}
            >
              按需加载
            </small>
          ) : null}
        </span>
      )}
    </div>
  );

  if (editing) {
    return (
      <Input
        autoFocus
        size="compact"
        className="h-6 min-w-[60px] select-text px-1.5"
        value={inputValue}
        onChange={(e) => {
          const text = readSafeInputValue(e.target);
          latestInputValueRef.current = text;
          setInputValue(text);
        }}
        onBlur={handleBlur}
        onKeyDown={handleKeyDown}
      />
    );
  }

  const confirmDisabled = Boolean(
    deferredValue && (deferredLoadState !== "loaded" || deferredViewOnly)
  );
  const dialogTitle = deferredViewOnly
    ? fieldLabel
      ? `查看：${fieldLabel}`
      : "查看内容"
    : fieldLabel
      ? `编辑：${fieldLabel}`
      : "编辑内容";

  return (
    <>
      {cellWrap}
      {modalHost
        ? createPortal(
            <WorkspaceDialog
              open
              title={dialogTitle}
              panelClassName={temporalKind ? "max-w-[480px]" : "max-w-[720px]"}
              onClose={cancelModal}
              footer={
                <>
                  <Button variant="outline" onClick={cancelModal}>
                    取消
                  </Button>
                  <Button disabled={confirmDisabled} onClick={finishModalEdit}>
                    确定
                  </Button>
                </>
              }
            >
              {/* 正文滚动容器会裁切聚焦框，四周留出余量。 */}
              <div className="py-1 pl-1">
                {deferredValue && deferredLoadState === "loading" ? (
                  <div role="status">正在加载完整值…</div>
                ) : deferredValue && deferredLoadState === "error" ? (
                  <Alert
                    variant="destructive"
                    title={`加载失败：${deferredLoadError}`}
                  >
                    <Button
                      variant="outline"
                      size="compact-sm"
                      className="my-1"
                      onClick={loadDeferredValue}
                    >
                      重试
                    </Button>
                  </Alert>
                ) : temporalKind && !deferredViewOnly ? (
                  <TemporalInput
                    kind={temporalKind}
                    label={fieldLabel}
                    value={inputValue}
                    onChange={(text) => {
                      latestInputValueRef.current = text;
                      setInputValue(text);
                    }}
                    autoFocus
                  />
                ) : (
                  <Textarea
                    aria-label={fieldLabel ?? "内容"}
                    className="h-[min(52vh,440px)] min-h-[200px] resize-y font-mono"
                    value={inputValue}
                    onChange={(e) => {
                      const text = readSafeInputValue(e.target);
                      latestInputValueRef.current = text;
                      setInputValue(text);
                    }}
                    autoFocus
                    readOnly={deferredViewOnly}
                  />
                )}
              </div>
            </WorkspaceDialog>,
            modalHost
          )
        : null}
    </>
  );
}

export const MemoEditableCell = memo(
  EditableCell,
  (prev, next) =>
    prev.value === next.value &&
    prev.pendingValue === next.pendingValue &&
    prev.hasPending === next.hasPending &&
    prev.onEdit === next.onEdit &&
    prev.loadFullValue === next.loadFullValue &&
    prev.acquireEditLease === next.acquireEditLease &&
    prev.displayText === next.displayText &&
    prev.cellKey === next.cellKey &&
    prev.onTabNavigate === next.onTabNavigate &&
    prev.fieldLabel === next.fieldLabel &&
    prev.readOnly === next.readOnly &&
    prev.readOnlyReason === next.readOnlyReason &&
    prev.forceStringSemantics === next.forceStringSemantics &&
    prev.temporalKind === next.temporalKind
);
