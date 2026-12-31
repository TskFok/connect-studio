import { useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import {
  saveConnectionTags,
  type ConnectionTag,
  type ConnectionTags,
} from "../../lib/localProductsApi";
import type { ConnectionProfile } from "../../lib/types";

export function connectionTagsFor(tags: ConnectionTags, connectionId: string): ConnectionTag[] {
  const value = Object.hasOwn(tags, connectionId) ? tags[connectionId] : undefined;
  return Array.isArray(value) ? value : [];
}

export function filterConnectionsByTag(
  profiles: ConnectionProfile[],
  tags: ConnectionTags,
  query: string,
  untagged = false,
) {
  const search = query.trim().toLocaleLowerCase();
  return profiles.filter((profile) => {
    const values = connectionTagsFor(tags, profile.id);
    return (
      (!untagged || values.length === 0) &&
      (!search || values.some((tag) => `${tag.key}=${tag.value}`.toLocaleLowerCase().includes(search)))
    );
  });
}

export function ConnectionTagsPanel({
  connectionId,
  connectionName,
  tags,
  onSaved,
}: {
  connectionId: string;
  connectionName: string;
  tags: ConnectionTag[];
  onSaved(id: string, tags: ConnectionTag[]): void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<ConnectionTag[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const save = async () => {
    const normalized = draft.map(({ key, value }) => ({ key: key.trim(), value: value.trim() }));
    if (
      normalized.some((tag) => !tag.key || !tag.value || tag.key.length > 40 || tag.value.length > 120) ||
      new Set(normalized.map((tag) => tag.key)).size !== normalized.length
    ) {
      setError("标签键和值不能为空，键不能重复；键最多 40 个字符，值最多 120 个字符。");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const saved = await saveConnectionTags(connectionId, normalized);
      onSaved(connectionId, saved);
      setEditing(false);
    } catch {
      setError("标签保存失败，请检查输入或本地存储后重试。");
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="grid min-w-0 gap-4" aria-label={`${connectionName} 连接标签`}>
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-3">
        {tags.length > 0 ? (
          <div className="flex min-w-0 flex-1 flex-wrap gap-2">
            {tags.map((tag) => <Badge key={tag.key} variant="secondary" className="max-w-full [overflow-wrap:anywhere]">{tag.key}={tag.value}</Badge>)}
          </div>
        ) : (
          <span className="text-xs text-muted-foreground">暂无标签</span>
        )}
        {!editing && (
          <Button
            variant="ghost"
            size="compact"
            aria-label={`管理标签 ${connectionName}`}
            onClick={() => {
              setDraft(tags.map((tag) => ({ ...tag })));
              setError(null);
              setEditing(true);
            }}
          >
            管理标签
          </Button>
        )}
      </div>
      {editing && (
        <div
          className="grid min-w-0 gap-4 rounded-sm border border-border bg-background p-4"
          role="group"
          aria-label={`编辑 ${connectionName} 标签`}
          aria-busy={busy}
        >
          {draft.map((tag, index) => (
            <div className="grid min-w-0 grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3" key={index}>
              <FormField label={`标签键 ${index + 1}`}>
                {(control) => <Input
                  {...control}
                  size="compact"
                  maxLength={40}
                  value={tag.key}
                  disabled={busy}
                  onChange={(event) => setDraft((current) => current.map((item, i) =>
                    i === index ? { ...item, key: event.target.value } : item,
                  ))}
                />}
              </FormField>
              <FormField label={`标签值 ${index + 1}`}>
                {(control) => <Input
                  {...control}
                  size="compact"
                  maxLength={120}
                  value={tag.value}
                  disabled={busy}
                  onChange={(event) => setDraft((current) => current.map((item, i) =>
                    i === index ? { ...item, value: event.target.value } : item,
                  ))}
                />}
              </FormField>
              <Button
                variant="ghost"
                size="compact"
                aria-label={`删除标签 ${index + 1}`}
                disabled={busy}
                onClick={() => setDraft((current) => current.filter((_, i) => i !== index))}
              >
                删除
              </Button>
            </div>
          ))}
          {error && <Toast kind="error" message={error} resetKey={errorToken} onClose={() => setError(null)} />}
          <div className="flex flex-wrap gap-2 border-t border-border pt-4">
            <Button
              variant="outline"
              size="compact"
              disabled={busy || draft.length >= 20}
              onClick={() => setDraft((current) => [...current, { key: "", value: "" }])}
            >
              添加标签
            </Button>
            <Button
              size="compact"
              disabled={busy}
              onClick={() => void save()}
            >
              保存标签
            </Button>
            <Button
              variant="ghost"
              size="compact"
              disabled={busy}
              onClick={() => setEditing(false)}
            >
              取消标签编辑
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}
