import { useRef, useState } from "react";

/** 管理 SqlPreviewModal 的状态；关闭或重新预览后忽略迟到的结果。 */
export function useSqlPreview() {
  const requestId = useRef(0);
  const [state, setState] = useState({
    open: false,
    loading: false,
    sql: [] as string[],
    error: null as string | null,
  });

  const close = () => {
    requestId.current += 1;
    setState((current) => ({ ...current, open: false, loading: false }));
  };

  const show = async (loadSql: () => Promise<string[]>) => {
    const id = ++requestId.current;
    const update = (patch: { sql?: string[]; error?: string }) => {
      if (id !== requestId.current) return;
      setState({ open: true, loading: false, sql: [], error: null, ...patch });
    };
    setState({ open: true, loading: true, sql: [], error: null });
    try {
      update({ sql: await loadSql() });
    } catch (e) {
      update({ error: e instanceof Error ? e.message : String(e) });
    }
  };

  return { modalProps: { ...state, onClose: close }, loading: state.loading, show };
}
