import { useEffect, useLayoutEffect, useRef, useState } from "react";

import Toast from "../../components/Toast";
import { getDatabaseOverview, selectDatabase } from "../../lib/tauri";
import type { ConnectionProfile } from "../../lib/types";
import { OptionSelect } from "@/components/ui/option-select";

interface BrowserDatabaseSelectProps {
  connectionId: string;
  activeDatabase: number;
  isCluster?: boolean;
  disabled?: boolean;
  refreshToken?: number;
  onProfileChanged: (profile: ConnectionProfile) => void;
  onSwitchingChange: (switching: boolean) => void;
}

const databases = Array.from({ length: 16 }, (_, database) => database);

export default function BrowserDatabaseSelect({
  connectionId,
  activeDatabase,
  isCluster = false,
  disabled = false,
  refreshToken = 0,
  onProfileChanged,
  onSwitchingChange,
}: BrowserDatabaseSelectProps) {
  const [switching, setSwitching] = useState(false);
  const [error, setError] = useState(false);
  const [keyCounts, setKeyCounts] = useState<Map<number, number | null>>(new Map());
  const mountedRef = useRef(false);
  const requestRef = useRef<symbol | null>(null);

  useLayoutEffect(() => {
    mountedRef.current = true;
    requestRef.current = null;
    setSwitching(false);
    setError(false);
    setKeyCounts(new Map());
    return () => {
      mountedRef.current = false;
      requestRef.current = null;
    };
  }, [connectionId]);

  useEffect(() => {
    let cancelled = false;
    void getDatabaseOverview(connectionId)
      .then((overview) => {
        if (!cancelled) {
          setKeyCounts(new Map(overview.map(({ database, key_count }) => [database, key_count])));
        }
      })
      .catch(() => {
        // Missing statistics must not look like empty databases or block SELECT.
        if (!cancelled) setKeyCounts(new Map());
      });
    return () => { cancelled = true; };
  }, [connectionId, activeDatabase, isCluster, refreshToken]);

  const handleChange = async (database: number) => {
    if (disabled || isCluster || requestRef.current !== null || database === activeDatabase
      || !Number.isInteger(database) || database < 0 || database > 15) {
      return;
    }

    const request = Symbol();
    requestRef.current = request;
    setSwitching(true);
    setError(false);
    onSwitchingChange(true);
    try {
      const profile = await selectDatabase({ connection_id: connectionId, database });
      // The backend has changed even if this selector was left while awaiting it.
      onProfileChanged(profile);
    } catch {
      if (mountedRef.current && requestRef.current === request) setError(true);
    } finally {
      if (mountedRef.current && requestRef.current === request) {
        requestRef.current = null;
        setSwitching(false);
      }
      // Release the connection-level lock even after this selector unmounts.
      onSwitchingChange(false);
    }
  };

  return (
    <>
      <div className="inline-flex flex-none items-center gap-2 whitespace-nowrap text-xs font-medium text-muted-foreground">
        <span aria-hidden="true">Db</span>
        <OptionSelect
          aria-label="切换数据库"
          aria-busy={switching}
          title={isCluster ? "Cluster 仅支持 DB 0" : undefined}
          value={String(isCluster ? 0 : activeDatabase)}
          disabled={disabled || switching || isCluster}
          onChange={(value) => void handleChange(Number(value))}
          options={(isCluster ? [0] : databases).map((database) => {
            const keyCount = keyCounts.get(database);
            return {
              value: String(database),
              label: `DB ${database}（${keyCount == null ? "—" : `${keyCount.toLocaleString("en-US")} keys`}）`,
            };
          })}
        />
      </div>
      {error && (
        <Toast
          kind="error"
          message="数据库切换失败，已保留当前 Db。"
          onClose={() => setError(false)}
        />
      )}
    </>
  );
}
