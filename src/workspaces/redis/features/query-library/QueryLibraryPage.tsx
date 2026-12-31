import { useEffect, useMemo, useRef, useState } from "react";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import Toast from "../../components/Toast";

import {
  deleteQueryLibraryItem,
  listQueryLibrary,
  saveQueryLibraryItem,
} from "../../lib/tauri";
import type { QueryLibraryItem, QueryLibraryItemInput } from "../../lib/types";
import QueryPackage from "./QueryPackage";
import {
  filterQueryLibraryItems,
  initialQueryLibraryPageState,
  normalizeQueryLibraryError,
  normalizeTags,
  type QueryLibraryPageState,
} from "./queryLibraryState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { eyebrowClass, formActionsClass, metaClass, pageDescriptionClass, pageHeadingClass, panelClass, panelHeadingClass, statusNoticeClass } from "../../components/classNames";

interface QueryLibraryPageProps {
  onFill(command: string): void;
}

const emptyDraft: QueryLibraryItemInput = {
  id: null,
  name: "",
  command: "",
  tags: [],
};

function draftFromItem(item: QueryLibraryItem): QueryLibraryItemInput {
  return {
    id: item.id,
    name: item.name,
    command: item.command,
    tags: item.tags,
  };
}

export function QueryLibraryPage({ onFill }: QueryLibraryPageProps) {
  const [state, setState] = useState<QueryLibraryPageState>(() => ({
    ...initialQueryLibraryPageState,
  }));
  const [draft, setDraft] = useState<QueryLibraryItemInput | null>(null);
  const [deleting, setDeleting] = useState(false);
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    state.items, state.query, state.loading, state.saving, draft, deleting,
  ]));
  const currentConfirmRef = useRef(confirm);
  currentConfirmRef.current = confirm;
  const mutationRef = useRef(false);
  const mountedRef = useRef(false);
  const requestRef = useRef(0);
  const visibleItems = useMemo(
    () => filterQueryLibraryItems(state.items, state.query),
    [state.items, state.query],
  );

  useEffect(() => {
    mountedRef.current = true;
    const requestId = requestRef.current + 1;
    requestRef.current = requestId;
    setState((current) => ({ ...current, loading: true, error: null }));

    void listQueryLibrary()
      .then((items) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setState((current) => ({ ...current, items, loading: false }));
        }
      })
      .catch((caught) => {
        if (mountedRef.current && requestRef.current === requestId) {
          setState((current) => ({
            ...current,
            loading: false,
            error: normalizeQueryLibraryError(caught),
          }));
        }
      });

    return () => {
      mountedRef.current = false;
      requestRef.current += 1;
    };
  }, []);

  const startNew = () => {
    setDraft({ ...emptyDraft, tags: [] });
    setState((current) => ({ ...current, error: null }));
  };

  const startEdit = (item: QueryLibraryItem) => {
    setDraft(draftFromItem(item));
    setState((current) => ({ ...current, error: null }));
  };

  const handleSave = async () => {
    if (!draft || state.loading || state.saving || mutationRef.current) {
      return;
    }
    const input: QueryLibraryItemInput = {
      ...draft,
      name: draft.name.trim(),
      command: draft.command.trim(),
      tags: draft.tags.map((tag) => tag.trim()).filter((tag) => tag.length > 0),
    };
    if (!input.name || !input.command) {
      setState((current) => ({
        ...current,
        error: normalizeQueryLibraryError({ code: "INVALID_CONNECTION" }),
      }));
      return;
    }

    mutationRef.current = true;
    setState((current) => ({ ...current, saving: true, error: null }));
    try {
      const saved = await saveQueryLibraryItem(input);
      if (!mountedRef.current) {
        return;
      }
      setState((current) => {
        const exists = current.items.some((item) => item.id === saved.id);
        return {
          ...current,
          items: exists
            ? current.items.map((item) => (item.id === saved.id ? saved : item))
            : [saved, ...current.items],
          saving: false,
          error: null,
        };
      });
      setDraft(null);
    } catch (caught) {
      if (mountedRef.current) {
        setState((current) => ({
          ...current,
          saving: false,
          error: normalizeQueryLibraryError(caught),
        }));
      }
    } finally {
      mutationRef.current = false;
    }
  };

  const handleDelete = async (item: QueryLibraryItem) => {
    if (state.loading || state.saving || mutationRef.current) return;
    if (!await confirm(`确认删除查询“${item.name}”？`)) return;
    if (!mountedRef.current || currentConfirmRef.current !== confirm || mutationRef.current) return;
    mutationRef.current = true;
    setDeleting(true);
    try {
      await deleteQueryLibraryItem(item.id);
      if (mountedRef.current) {
        setState((current) => ({
          ...current,
          items: current.items.filter((currentItem) => currentItem.id !== item.id),
          error: null,
        }));
        setDraft((current) => current?.id === item.id ? null : current);
      }
    } catch (caught) {
      if (mountedRef.current) {
        setState((current) => ({
          ...current,
          error: normalizeQueryLibraryError(caught),
        }));
      }
    } finally {
      mutationRef.current = false;
      if (mountedRef.current) setDeleting(false);
    }
  };

  return (
    <section className="flex min-w-0 flex-col gap-3.5" aria-labelledby="query-library-page-title">
      {confirmationDialog}
      <div className={pageHeadingClass}>
        <div>
          <p className={eyebrowClass}>QUERY LIBRARY</p>
          <h2 id="query-library-page-title">Query Library</h2>
          <p className={pageDescriptionClass}>保存常用 Redis 命令，随时回填到 Workbench。</p>
        </div>
        <Button size="compact" onClick={startNew}>
          新建查询
        </Button>
      </div>

      <QueryPackage disabled={state.loading || state.saving || deleting} onImported={(items) => setState((current) => ({ ...current, items: [...items, ...current.items] }))} />

      {state.error ? <Toast kind="error" message={state.error.message} resetKey={state} onClose={() => setState((current) => ({ ...current, error: null }))} /> : null}

      <FormField label="搜索" className="max-w-[560px]">
        {(control) => (
          <Input
            {...control}
            size="compact"
            aria-label="搜索已保存查询"
            data-primary-input="query-library"
            value={state.query}
            placeholder="按名称、命令或标签搜索"
            onChange={(event) =>
              setState((current) => ({ ...current, query: event.target.value }))
            }
          />
        )}
      </FormField>

      {state.loading ? (
        <p role="status" className={statusNoticeClass}>
          加载已保存查询…
        </p>
      ) : visibleItems.length > 0 ? (
        <div className="grid gap-2.5" aria-label="已保存查询">
          {visibleItems.map((item) => (
            <article className={panelClass} key={item.id}>
              <div className="flex items-start justify-between gap-4">
                <div>
                  <h3 className="m-0 text-sm font-medium">{item.name}</h3>
                  <code className="mt-1.5 block whitespace-pre-wrap break-words">{item.command}</code>
                </div>
                <time className={cn(metaClass, "shrink-0")} dateTime={new Date(item.updated_at).toISOString()}>
                  {new Date(item.updated_at).toLocaleDateString("zh-CN")}
                </time>
              </div>
              {item.tags.length > 0 ? (
                <div className="mt-3.5 flex flex-wrap gap-1.5" aria-label={`${item.name} 标签`}>
                  {item.tags.map((tag) => (
                    <Badge key={tag} variant="outline" className="font-normal text-muted-foreground">{tag}</Badge>
                  ))}
                </div>
              ) : null}
              <div className={cn(formActionsClass, "mt-4 border-t border-border pt-3.5")}>
                <Button
                  size="compact"
                  onClick={() => onFill(item.command)}
                >
                  回填 Workbench {item.name}
                </Button>
                <Button
                  variant="outline"
                  size="compact"
                  onClick={() => startEdit(item)}
                >
                  编辑查询 {item.name}
                </Button>
                <Button
                  variant="destructive-outline"
                  size="compact"
                  disabled={state.saving || deleting}
                  onClick={() => void handleDelete(item)}
                >
                  删除查询 {item.name}
                </Button>
              </div>
            </article>
          ))}
        </div>
      ) : (
        <div className="flex min-h-60 flex-col items-start justify-center rounded-md border border-dashed border-input bg-surface p-8 [&>h2]:m-0 [&>h2]:text-base [&>h2]:font-medium [&>p]:mb-5 [&>p]:mt-2 [&>p]:max-w-[60ch] [&>p]:text-xs [&>p]:leading-normal [&>p]:text-muted-foreground">
          <p>{state.query ? "没有匹配的已保存查询" : "还没有已保存查询"}</p>
          <Button variant="outline" size="compact" onClick={startNew}>
            新建查询
          </Button>
        </div>
      )}

      {draft ? (
        <section className={cn(panelClass, "grid gap-3.5")} aria-labelledby="query-library-editor-title">
          <div className={panelHeadingClass}>
            <div>
              <p className={eyebrowClass}>SAVE QUERY</p>
              <h2 id="query-library-editor-title">
                {draft.id ? "编辑查询" : "新建查询"}
              </h2>
            </div>
          </div>
          <FormField label="查询名称">
            {(control) => (
              <Input
                {...control}
                size="compact"
                value={draft.name}
                onChange={(event) =>
                  setDraft((current) => (current ? { ...current, name: event.target.value } : current))
                }
              />
            )}
          </FormField>
          <FormField label="Redis 命令">
            {(control) => (
              <Textarea
                {...control}
                size="compact"
                value={draft.command}
                rows={4}
                onChange={(event) =>
                  setDraft((current) =>
                    current ? { ...current, command: event.target.value } : current,
                  )
                }
              />
            )}
          </FormField>
          <FormField label="标签">
            {(control) => (
              <Input
                {...control}
                size="compact"
                value={draft.tags.join(", ")}
                placeholder="例如：用户, 读取"
                onChange={(event) =>
                  setDraft((current) =>
                    current ? { ...current, tags: normalizeTags(event.target.value) } : current,
                  )
                }
              />
            )}
          </FormField>
          <div className={cn(formActionsClass, "mt-5 justify-end")}>
            <Button
              size="compact"
              disabled={state.saving || deleting}
              onClick={() => void handleSave()}
            >
              保存查询
            </Button>
            <Button
              variant="outline"
              size="compact"
              disabled={state.saving}
              onClick={() => setDraft(null)}
            >
              取消
            </Button>
          </div>
        </section>
      ) : null}
    </section>
  );
}

export default QueryLibraryPage;
