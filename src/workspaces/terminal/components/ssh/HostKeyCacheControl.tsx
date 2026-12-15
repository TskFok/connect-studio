import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Loader2, Trash2 } from "lucide-react";

interface HostKeyCacheControlProps {
  connectionId: string | null;
  host: string;
  port: number;
}

function HostKeyCacheTargetControl({ host, port }: Pick<HostKeyCacheControlProps, "host" | "port">) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; message: string } | null>(null);
  const clearingRef = useRef(false);
  const validTarget = host.length > 0 && Number.isInteger(port) && port >= 1 && port <= 65535;

  const clearCache = async () => {
    if (!validTarget || clearingRef.current) return;
    clearingRef.current = true;
    setBusy(true);
    setResult(null);
    try {
      const removed = await invoke<number>("ssh_host_key_clear", { host, port });
      setResult({
        ok: true,
        message: removed > 0
          ? `已清除 ${removed} 条主机密钥缓存，下次连接时需重新确认指纹。`
          : "未找到该主机与端口的密钥缓存。",
      });
    } catch (error) {
      setResult({ ok: false, message: `清除失败：${error instanceof Error ? error.message : String(error)}` });
    } finally {
      clearingRef.current = false;
      setBusy(false);
    }
  };

  return (
    <div className="cs-conn-toggle-card" style={{ flexDirection: "column", alignItems: "stretch" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div className="cs-conn-toggle-meta">
          <div>
            <span className="cs-conn-toggle-title">主机密钥缓存</span>
            <span className="cs-conn-toggle-desc" style={{ wordBreak: "break-all" }}>
              <span className="mono">{host || "未填写主机"}:{port}</span> · 清除本应用 known_hosts 记录后，下次连接将重新核验指纹
            </span>
          </div>
        </div>
        <button
          type="button"
          className="cs-conn-btn is-sm is-danger"
          disabled={busy || !validTarget}
          onClick={() => void clearCache()}
        >
          {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Trash2 className="h-3.5 w-3.5" />}
          <span>{busy ? "正在清除…" : "清除主机密钥缓存"}</span>
        </button>
      </div>
      {result && (
        <p
          role={result.ok ? "status" : "alert"}
          className={`cs-conn-banner ${result.ok ? "is-ok" : "is-danger"}`}
          style={{ margin: 0, wordBreak: "break-all" }}
        >
          {result.message}
        </p>
      )}
    </div>
  );
}

export function HostKeyCacheControl({ connectionId, host, port }: HostKeyCacheControlProps) {
  if (connectionId === null) return null;
  const normalizedHost = host.trim();
  return (
    <HostKeyCacheTargetControl
      // 切换连接或目标时重建状态，让旧请求的结果留在已卸载的实例中。
      key={JSON.stringify([connectionId, normalizedHost, port])}
      host={normalizedHost}
      port={port}
    />
  );
}
