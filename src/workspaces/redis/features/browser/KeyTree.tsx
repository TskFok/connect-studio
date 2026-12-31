import { displayKey, isBinary, keyToBytes, bytesToInput } from "../../lib/redisBytes";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useMemo, useState } from "react";

import type { KeySummary } from "../../lib/types";
import { keyTypeLabel } from "./browserState";
import VirtualKeyRows from "./VirtualKeyRows";
import { Checkbox } from "@/components/ui/checkbox";
import { cn } from "@/lib/utils";
import { helpClass } from "../../components/classNames";

interface KeyRowsProps {
  keys: KeySummary[];
  separator?: string;
  selectedKey: string | null;
  selectedKeys: string[];
  loading: boolean;
  onSelect(key: string): void;
  onToggleSelect(key: string): void;
}

export function KeyRow({ summary, selected, checked, loading, onSelect, onToggleSelect, label }: {
  summary: KeySummary;
  selected: boolean;
  checked: boolean;
  loading: boolean;
  onSelect(key: string): void;
  onToggleSelect(key: string): void;
  label?: string;
}) {
  return <div data-key-row className={cn("flex h-11 w-full items-stretch gap-3 rounded-sm border border-transparent bg-surface-muted transition-colors hover:border-primary hover:bg-accent", selected && "border-primary bg-accent")}>
    <Checkbox
    className="ml-2.5 self-center"
    aria-label={`选择键 ${displayKey(summary.key)}`}
    checked={checked}
    onChange={() => onToggleSelect(summary.key)}
    disabled={loading}
  />
    <button
    type="button"
    data-row-action
    className="flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-3 bg-transparent px-2.5 py-0 text-left text-inherit focus-visible:-outline-offset-2"
    aria-label={displayKey(summary.key)}
    aria-pressed={selected}
    onClick={() => onSelect(summary.key)}
    disabled={loading}
  >
      <span className="flex min-w-0 flex-1 items-center gap-2 [&>code]:min-w-0 [&>code]:flex-1 [&>code]:truncate">
        <code title={displayKey(summary.key)}>{label ?? displayKey(summary.key)}</code>
        {isBinary(keyToBytes(summary.key)) && <span className="shrink-0 font-mono text-[10px] uppercase text-primary">二进制</span>}
        {summary.key_type && <span data-key-type className="shrink-0 font-mono text-[10px] uppercase text-primary">{keyTypeLabel(summary.key_type)}</span>}
      </span>
    </button>
  </div>;
}

interface KeyFolder {
  segment: string;
  prefix: string;
  folders: Map<string, KeyFolder>;
  leaves: { summary: KeySummary; label: string }[];
  count: number;
}

function buildFolders(keys: KeySummary[], separator: string): KeyFolder {
  const root: KeyFolder = { segment: "", prefix: "", folders: new Map(), leaves: [], count: keys.length };
  const folders = [root];
  for (const summary of keys) {
    const rawKey = keyToBytes(summary.key);
    const textKey = isBinary(rawKey) ? null : bytesToInput(rawKey, "utf8");
    const segments = textKey !== null && separator ? textKey.split(separator) : [displayKey(summary.key)];
    let folder = root;
    // Keep deeply delimited names usable without creating unbounded nesting.
    const folderDepth = Math.min(segments.length - 1, 32);
    for (let index = 0; index < folderDepth; index += 1) {
      const segment = segments[index];
      let next = folder.folders.get(segment);
      if (!next) {
        next = { segment, prefix: `${folder.prefix}${segment}${separator}`, folders: new Map(), leaves: [], count: 0 };
        folder.folders.set(segment, next);
        folders.push(next);
      }
      next.count += 1;
      folder = next;
    }
    folder.leaves.push({ summary, label: segments.slice(folderDepth).join(separator) || "（空段）" });
  }
  // SCAN order is unstable. Sort each level once when the scanned keys change.
  for (const folder of folders) {
    folder.folders = new Map([...folder.folders].sort(([left], [right]) => left.localeCompare(right, "en")));
    folder.leaves.sort((left, right) => left.summary.key.localeCompare(right.summary.key, "en"));
  }
  return root;
}

export function KeyTree({ keys, separator = ":", selectedKey, selectedKeys, loading, onSelect, onToggleSelect }: KeyRowsProps) {
  const root = useMemo(() => buildFolders(keys, separator), [keys, separator]);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const checked = useMemo(() => new Set(selectedKeys), [selectedKeys]);
  type TreeRow = { id: string; depth: number } & (
    { folder: KeyFolder } | { summary: KeySummary; label: string }
  );
  const rows = useMemo(() => {
    const visible: TreeRow[] = [];
    const visit = (folder: KeyFolder, depth: number) => {
      for (const child of folder.folders.values()) {
        visible.push({ id: `folder:${child.prefix}`, folder: child, depth });
        if (expanded.has(child.prefix)) visit(child, depth + 1);
      }
      for (const leaf of folder.leaves) {
        visible.push({ id: `key:${leaf.summary.key}`, ...leaf, depth });
      }
    };
    visit(root, 0);
    return visible;
  }, [root, expanded]);

  return <div className="flex min-h-36 flex-1 flex-col">
    <p className={helpClass}>{separator ? `按 ${separator} 前缀自动分类，目录优先，按名称排序。` : "按完整键名排序。"}数量为匹配键总数。</p>
    <VirtualKeyRows items={rows} label="Redis 键树" rowKey={(row) => row.id} rowDepth={(row) => row.depth}
      renderRow={(row) => {
        if (!("folder" in row)) return <KeyRow summary={row.summary} label={row.depth ? row.label : undefined}
          selected={selectedKey === row.summary.key} checked={checked.has(row.summary.key)} loading={loading}
          onSelect={onSelect} onToggleSelect={onToggleSelect} />;
        const child = row.folder;
        return <button
        type="button"
        data-row-action
        className="flex h-11 w-full cursor-pointer items-center gap-2 rounded-sm border border-transparent bg-surface-muted px-2.5 py-0 text-left text-foreground hover:bg-accent focus-visible:-outline-offset-2 [&>code]:min-w-0 [&>code]:truncate [&>svg]:size-3.5 [&>svg]:shrink-0"
        aria-expanded={expanded.has(child.prefix)}
        aria-label={`${expanded.has(child.prefix) ? "折叠" : "展开"}前缀 ${child.prefix}`}
        title={child.prefix}
        onClick={() => setExpanded((current) => {
            const next = new Set(current);
            if (next.has(child.prefix)) next.delete(child.prefix); else next.add(child.prefix);
            return next;
          })}
      >
          {expanded.has(child.prefix) ? <ChevronDown /> : <ChevronRight />}
          <code>{child.segment || "（空段）"}{separator}</code>
          <span className="ml-auto text-[11px] text-muted-foreground">{child.count}</span>
        </button>;
      }} />
  </div>;
}
