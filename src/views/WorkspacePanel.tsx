import type { ReactNode } from "react";
import { OpenLogDirectory } from "./OpenLogDirectory";

/* 工作台尚未挂载时，由外壳在其位置显示的内容。 */

function AlertPanel({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="ws-error-boundary" role="alert">
      <h2>{title}</h2>
      {children}
      <OpenLogDirectory />
    </div>
  );
}

/** 未能启动的工作台只展示原因，不加载。 */
export function WorkspaceUnavailable({ label, reason }: { label: string; reason: string }) {
  return (
    <AlertPanel title={`${label}工作台未能启动`}>
      <p>{reason}</p>
      <p>该工作台已暂时停用，已保存的数据不会被改动。解决问题后请重新启动应用。</p>
    </AlertPanel>
  );
}

export function WorkspaceLoading({ label }: { label: string }) {
  return <div className="cs-sheet ws-loading" role="status">{`正在加载${label}工作台…`}</div>;
}

export function WorkspaceLoadFailure({ label, error, onRetry }: { label: string; error: unknown; onRetry: () => void }) {
  return (
    <AlertPanel title={`${label}工作台加载失败`}>
      <p>{error instanceof Error ? error.message : String(error)}</p>
      <p>其他工作台不受影响，已保存的数据不会被改动。如果重试无效，可刷新页面；刷新会关闭所有工作台中的会话，并丢失未保存的内容。</p>
      <div className="ws-error-boundary-actions">
        <button type="button" className="btn primary" onClick={onRetry}>重试</button>
        {/* WebKit 会记住依赖模块的加载失败，此时重试无效，只能刷新。 */}
        <button type="button" className="btn" onClick={() => window.location.reload()}>刷新页面</button>
      </div>
    </AlertPanel>
  );
}
