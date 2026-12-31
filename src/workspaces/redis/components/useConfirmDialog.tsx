import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";

interface ConfirmationOptions {
  title?: string;
  confirmLabel?: string;
  danger?: boolean;
}

interface Confirmation {
  message: string;
  options: ConfirmationOptions;
  scope: object;
  resolve: (accepted: boolean) => void;
}

/**
 * 以 Promise 形式请求二次确认，同一时间只处理一个请求。
 * `scope` 标识确认所属的对象（连接、数据库、键…），变化或卸载时未完成的确认视为取消。
 */
export function useConfirmDialog(scope: string): {
  confirm: (message: string, options?: ConfirmationOptions) => Promise<boolean>;
  confirmationDialog: ReactNode;
} {
  // 每次切换都生成新标识，回到原来的 scope 后旧回调也不再有效。
  const scopeToken = useMemo(() => ({ scope }), [scope]);
  const activeScope = useRef<object | null>(null);
  const pendingRef = useRef<Confirmation | null>(null);
  const [pending, setPending] = useState<Confirmation | null>(null);

  useLayoutEffect(() => {
    activeScope.current = scopeToken;
    return () => {
      activeScope.current = null;
      const request = pendingRef.current;
      pendingRef.current = null;
      request?.resolve(false);
    };
  }, [scopeToken]);

  const confirm = useCallback((message: string, options: ConfirmationOptions = {}): Promise<boolean> => {
    if (activeScope.current !== scopeToken || pendingRef.current) return Promise.resolve(false);
    return new Promise((resolve) => {
      const request: Confirmation = { message, options, scope: scopeToken, resolve };
      pendingRef.current = request;
      setPending(request);
    });
  }, [scopeToken]);

  const finish = useCallback((request: Confirmation, accepted: boolean) => {
    if (pendingRef.current !== request) return;
    pendingRef.current = null;
    setPending(null);
    request.resolve(accepted && activeScope.current === request.scope);
  }, []);

  const confirmationDialog = pending && pending.scope === scopeToken ? (
    <ConfirmDialog
      open
      title={pending.options.title ?? "确认删除"}
      confirmLabel={pending.options.confirmLabel ?? "确认删除"}
      destructive={pending.options.danger !== false}
      onConfirm={() => finish(pending, true)}
      onCancel={() => finish(pending, false)}
    >
      <p className="m-0 whitespace-pre-wrap">{pending.message}</p>
    </ConfirmDialog>
  ) : null;

  return { confirm, confirmationDialog };
}
