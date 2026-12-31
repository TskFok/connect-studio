import { Filter } from "lucide-react";
import { useCallback, useMemo, useRef, useState } from "react";
import type { KeySummary } from "../../lib/types";
import { KeyRow, KeyTree } from "./KeyTree";
import ScanFilterDialog from "./ScanFilterDialog";
import VirtualKeyRows from "./VirtualKeyRows";
import { Button } from "@/components/ui/button";
import { emptyTextClass, eyebrowClass, metaClass, panelHeadingClass, statusNoticeClass } from "../../components/classNames";

interface KeyListProps {
  pattern: string;
  keyType: string;
  keys: KeySummary[];
  selectedKey: string | null;
  selectedKeys: string[];
  arraySupported?: boolean;
  vectorSetSupported?: boolean;
  loading: boolean;
  scanFailed: boolean;
  busy?: boolean;
  onPatternChange: (pattern: string) => void;
  onPatternKeyDown: (event: React.KeyboardEvent<HTMLInputElement>) => void;
  onKeyTypeChange: (keyType: string) => void;
  onSelect: (key: string) => void;
  onToggleSelect: (key: string) => void;
}

export function KeyList({
  pattern,
  keyType,
  keys,
  selectedKey,
  selectedKeys,
  arraySupported = false,
  vectorSetSupported = false,
  loading,
  scanFailed,
  busy = false,
  onPatternChange,
  onPatternKeyDown,
  onKeyTypeChange,
  onSelect,
  onToggleSelect,
}: KeyListProps) {
  const [view, setView] = useState<"flat" | "tree">("tree");
  const [separator, setSeparator] = useState(":");
  const [filtersOpen, setFiltersOpen] = useState(false);
  const filterTrigger = useRef<HTMLButtonElement>(null);
  const closeFilters = useCallback(() => setFiltersOpen(false), []);
  const hasFilters = (pattern.trim() || "*") !== "*" || keyType !== "";
  // Detail requests block interactions without adding a scan status above the keys.
  const controlsDisabled = loading || busy;
  const checkedKeys = useMemo(() => new Set(selectedKeys), [selectedKeys]);
  return (
    <section className="relative flex min-h-0 min-w-0 flex-col overflow-auto overscroll-contain rounded-md border border-border bg-surface p-4 shadow-sm" aria-labelledby="key-list-title">
      <div className={panelHeadingClass}>
        <div>
          <p className={eyebrowClass}>SCAN</p>
          <h2 id="key-list-title">键列表</h2>
        </div>
        <span className={metaClass} aria-label={`当前 ${keys.length} 个键`}>
          {keys.length} 个
        </span>
      </div>

      <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex gap-1.5" role="group" aria-label="键显示方式">
          <Button variant="outline" size="compact" className="aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-primary" aria-pressed={view === "flat"} onClick={() => setView("flat")}>平铺</Button>
          <Button variant="outline" size="compact" className="aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-primary" aria-pressed={view === "tree"} onClick={() => setView("tree")}>树形</Button>
        </div>
        <div className="ml-auto flex items-center gap-2">
          <Button
          variant="outline"
          size="compact"
          ref={filterTrigger}
          className="data-[active=true]:border-primary data-[active=true]:bg-accent data-[active=true]:text-primary"
          data-primary-input="browser"
          aria-label="筛选"
          aria-haspopup="dialog"
          aria-expanded={filtersOpen}
          data-active={hasFilters}
          title={hasFilters ? "筛选已启用" : "筛选"}
          onClick={() => {
              filterTrigger.current?.focus({ preventScroll: true });
              setFiltersOpen(true);
            }}
        >
            <Filter />
            筛选
          </Button>
        </div>
      </div>

      {filtersOpen ? (
        <ScanFilterDialog pattern={pattern} keyType={keyType} separator={separator} showSeparator={view === "tree"}
          arraySupported={arraySupported} vectorSetSupported={vectorSetSupported} loading={controlsDisabled}
          onPatternChange={onPatternChange} onPatternKeyDown={onPatternKeyDown} onKeyTypeChange={onKeyTypeChange}
          onSeparatorChange={setSeparator} onClose={closeFilters} />
      ) : null}

      {loading ? (
        <p role="status" aria-live="polite" className={statusNoticeClass}>
          正在扫描键…
        </p>
      ) : null}

      {loading ? null : scanFailed ? (
        <p className={emptyTextClass}>键列表加载失败，请刷新重试。</p>
      ) : keys.length === 0 ? (
        <p className={emptyTextClass}>
          没有匹配的键。
        </p>
      ) : view === "tree" ? (
        <KeyTree key={JSON.stringify([pattern, keyType, separator])} separator={separator} keys={keys} selectedKey={selectedKey}
          selectedKeys={selectedKeys} loading={controlsDisabled} onSelect={onSelect} onToggleSelect={onToggleSelect} />
      ) : (
        <VirtualKeyRows key={JSON.stringify([pattern, keyType])} items={keys} label="Redis 键列表"
          rowKey={(summary) => summary.key}
          renderRow={(summary) => <KeyRow summary={summary} selected={summary.key === selectedKey}
            checked={checkedKeys.has(summary.key)} loading={controlsDisabled}
            onSelect={onSelect} onToggleSelect={onToggleSelect} />} />
      )}
    </section>
  );
}

export default KeyList;
