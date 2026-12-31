import { requestWritesPaused } from '../../lib/requestPersistence';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { confirm, message } from '@tauri-apps/plugin-dialog';
import type { KeyValueField, ProjectGlobalVariable } from '../../types';
import { useRequestStore } from '../../stores/requestStore';
import type { ProjectEnvironmentEditorContext } from '../../hooks/useProjectEnvironmentEditor';
import { getProject } from '../../lib/db';
import { DEFAULT_PROJECT_ENVIRONMENTS, getProjectBaseUrl, getProjectHeaderRows } from '../../lib/projectMerge';
import { ignoreShortcut, topDialog } from '../../lib/shortcutScope';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { OptionSelect } from '@/components/ui/option-select';
import { cn } from '@/lib/utils';
import { KeyValueTable, RowToggle } from '../KeyValueTable';

const sectionTitleClass = 'mb-1.5 mt-3 text-xs font-semibold';
const fieldClass = 'grid grid-cols-[72px_minmax(0,1fr)] items-center gap-2 text-xs text-muted-foreground';

const GLOBAL_AUTOSAVE_DEBOUNCE_MS = 550;

const EMPTY_KV: KeyValueField = { key: '', value: '', description: '', enabled: true };
const EMPTY_GLOBAL_VARIABLE: ProjectGlobalVariable = {
  key: '',
  value: '',
  description: '',
  enabled: true,
  target: 'body',
};

const VARIABLE_TARGETS = [
  { value: 'params', label: 'Params' },
  { value: 'body', label: 'Body' },
] as const;

type EnvironmentEditMode = 'create' | 'rename' | null;

function withTrailingEmpty(rows: KeyValueField[]): KeyValueField[] {
  if (rows.length === 0) return [{ ...EMPTY_KV }];
  const last = rows[rows.length - 1];
  if (last.key || last.value) return [...rows, { ...EMPTY_KV }];
  return rows;
}

function withTrailingEmptyVariable(rows: ProjectGlobalVariable[]): ProjectGlobalVariable[] {
  if (rows.length === 0) return [{ ...EMPTY_GLOBAL_VARIABLE }];
  const last = rows[rows.length - 1];
  if (last.key || last.value) return [...rows, { ...EMPTY_GLOBAL_VARIABLE }];
  return rows.map((row) => ({ ...row, target: row.target ?? 'body' }));
}

function getVariableRowsForEditing(
  environmentVariables: ProjectGlobalVariable[] | undefined,
  legacyVariables: ProjectGlobalVariable[] | undefined
): ProjectGlobalVariable[] {
  if (environmentVariables && environmentVariables.length > 0) return environmentVariables;
  return legacyVariables ?? [];
}

function nextEnvironmentId(): string {
  return `env-${Date.now().toString(36)}`;
}

export function ProjectGlobalsPanel({ context, keyboardShortcutsEnabled = true }: {
  context?: ProjectEnvironmentEditorContext;
  keyboardShortcutsEnabled?: boolean;
} = {}) {
  const requestProjectId = useRequestStore((s) => s.currentProjectId);
  const requestProjectGlobalConfig = useRequestStore((s) => s.projectGlobalConfig);
  const updateRequestProjectGlobalConfig = useRequestStore((s) => s.updateProjectGlobalConfig);
  const flushRequestProjectGlobalsDraft = useRequestStore((s) => s.flushProjectGlobalsDraft);
  const currentProjectId = context ? context.projectId : requestProjectId;
  const projectGlobalConfig = context ? context.config : requestProjectGlobalConfig;
  const updateProjectGlobalConfig = context ? context.updateConfig : updateRequestProjectGlobalConfig;
  const flushProjectGlobalsDraft = context ? context.flush : flushRequestProjectGlobalsDraft;

  const panel = useRef<HTMLDivElement>(null);
  const [projectName, setProjectName] = useState('');
  const [environmentEditMode, setEnvironmentEditMode] = useState<EnvironmentEditMode>(null);
  const [environmentNameDraft, setEnvironmentNameDraft] = useState('');

  const persistFingerprint = useMemo(
    () => (projectGlobalConfig ? JSON.stringify(projectGlobalConfig) : ''),
    [projectGlobalConfig]
  );

  useEffect(() => {
    if (currentProjectId == null || !projectGlobalConfig) return;
    const t = window.setTimeout(() => {
      // 备份会主动保存两处环境草稿，避免旧的防抖定时器在替换期间重复写库。
      if (!requestWritesPaused()) void flushProjectGlobalsDraft();
    }, GLOBAL_AUTOSAVE_DEBOUNCE_MS);
    return () => window.clearTimeout(t);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 配置内容变化由 persistFingerprint 追踪
  }, [currentProjectId, persistFingerprint, flushProjectGlobalsDraft]);

  useEffect(() => {
    if (!keyboardShortcutsEnabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 's' && e.key !== 'S') return;
      if (!(e.metaKey || e.ctrlKey) || ignoreShortcut(e)) return;
      const dialog = topDialog();
      // 本面板所在的弹窗不算阻挡。
      if (dialog && !dialog.contains(panel.current)) return;
      e.preventDefault();
      void (async () => {
        const ok = await flushProjectGlobalsDraft();
        if (ok) {
          await message('已保存', { title: 'Connect Studio', kind: 'info' });
        } else {
          await message('保存失败，请稍后重试或查看控制台日志。', { title: 'Connect Studio', kind: 'error' });
        }
      })();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [flushProjectGlobalsDraft, keyboardShortcutsEnabled]);

  useEffect(() => {
    if (currentProjectId == null) {
      setProjectName('');
      return;
    }
    void getProject(currentProjectId).then((row) => setProjectName(row?.name ?? ''));
  }, [currentProjectId]);

  const environments = projectGlobalConfig?.environments?.length
    ? projectGlobalConfig.environments
    : DEFAULT_PROJECT_ENVIRONMENTS;
  const activeEnvironmentId = projectGlobalConfig?.activeEnvironmentId ?? environments[0]?.id ?? 'dev';
  const activeEnvironment = environments.find((env) => env.id === activeEnvironmentId) ?? environments[0];
  const activeEnvironmentBaseUrl = getProjectBaseUrl(projectGlobalConfig);
  const configuredVariableRows = getVariableRowsForEditing(activeEnvironment?.variables, projectGlobalConfig?.variables);
  const variableRows = withTrailingEmptyVariable(configuredVariableRows);
  const configuredHeaderRows = getProjectHeaderRows(projectGlobalConfig);
  const headerRows = withTrailingEmpty(configuredHeaderRows);
  const configuredHeaderCount = configuredHeaderRows.filter((row) => row.key || row.value).length;
  const configuredVariableCount = configuredVariableRows.filter((row) => row.key || row.value).length;

  const patchConfig = useCallback(
    (patch: Partial<NonNullable<typeof projectGlobalConfig>>) => {
      if (!projectGlobalConfig || currentProjectId == null) return;
      updateProjectGlobalConfig({ ...projectGlobalConfig, ...patch });
    },
    [projectGlobalConfig, currentProjectId, updateProjectGlobalConfig]
  );

  const patchActiveEnvironment = useCallback(
    (patch: Partial<NonNullable<typeof activeEnvironment>>) => {
      if (!projectGlobalConfig || currentProjectId == null || !activeEnvironment) return;
      const nextEnvs = environments.map((env) =>
        env.id === activeEnvironment.id ? { ...env, ...patch } : env
      );
      updateProjectGlobalConfig({ ...projectGlobalConfig, environments: nextEnvs, activeEnvironmentId: activeEnvironment.id });
    },
    [projectGlobalConfig, currentProjectId, activeEnvironment, environments, updateProjectGlobalConfig]
  );

  const patchHeaders = useCallback(
    (next: KeyValueField[]) => {
      patchActiveEnvironment({ headers: next });
    },
    [patchActiveEnvironment]
  );

  const patchVariables = useCallback(
    (next: ProjectGlobalVariable[]) => {
      patchActiveEnvironment({ variables: next });
    },
    [patchActiveEnvironment]
  );

  const patchHeaderRow = useCallback(
    (i: number, patch: Partial<KeyValueField>) => {
      const next = headerRows.map((r) => ({ ...r }));
      next[i] = { ...next[i], ...patch };
      const last = next[next.length - 1];
      if (last.key || last.value) next.push({ ...EMPTY_KV });
      patchHeaders(next);
    },
    [headerRows, patchHeaders]
  );

  const removeHeaderRow = useCallback(
    (i: number) => {
      let next = headerRows.filter((_, idx) => idx !== i);
      if (next.length === 0) next = [{ ...EMPTY_KV }];
      const last = next[next.length - 1];
      if (last.key || last.value) next = [...next, { ...EMPTY_KV }];
      patchHeaders(next);
    },
    [headerRows, patchHeaders]
  );

  const addHeaderRow = useCallback(() => {
    patchHeaders([...headerRows, { ...EMPTY_KV }]);
  }, [headerRows, patchHeaders]);

  const patchVariableRow = useCallback(
    (i: number, patch: Partial<ProjectGlobalVariable>) => {
      const next = variableRows.map((r) => ({ ...r }));
      next[i] = { ...next[i], ...patch };
      const last = next[next.length - 1];
      if (last.key || last.value) next.push({ ...EMPTY_GLOBAL_VARIABLE });
      patchVariables(next);
    },
    [variableRows, patchVariables]
  );

  const removeVariableRow = useCallback(
    (i: number) => {
      let next = variableRows.filter((_, idx) => idx !== i);
      if (next.length === 0) next = [{ ...EMPTY_GLOBAL_VARIABLE }];
      const last = next[next.length - 1];
      if (last.key || last.value) next = [...next, { ...EMPTY_GLOBAL_VARIABLE }];
      patchVariables(next);
    },
    [variableRows, patchVariables]
  );

  const addVariableRow = useCallback(() => {
    patchVariables([...variableRows, { ...EMPTY_GLOBAL_VARIABLE }]);
  }, [variableRows, patchVariables]);

  const beginAddEnvironment = useCallback(() => {
    setEnvironmentEditMode('create');
    setEnvironmentNameDraft('新环境');
  }, []);

  const beginRenameEnvironment = useCallback(() => {
    if (!activeEnvironment) return;
    setEnvironmentEditMode('rename');
    setEnvironmentNameDraft(activeEnvironment.name);
  }, [activeEnvironment]);

  const cancelEnvironmentEdit = useCallback(() => {
    setEnvironmentEditMode(null);
    setEnvironmentNameDraft('');
  }, []);

  const submitEnvironmentEdit = useCallback(() => {
    if (!projectGlobalConfig) return;
    const name = environmentNameDraft.trim();
    if (!name) return;
    if (environmentEditMode === 'create') {
      const id = nextEnvironmentId();
      patchConfig({
        environments: [...environments, { id, name, baseUrl: '', headers: [], variables: [] }],
        activeEnvironmentId: id,
      });
      cancelEnvironmentEdit();
      return;
    }
    if (environmentEditMode !== 'rename' || !activeEnvironment) return;
    patchConfig({
      environments: environments.map((env) =>
        env.id === activeEnvironment.id ? { ...env, name } : env
      ),
    });
    cancelEnvironmentEdit();
  }, [
    projectGlobalConfig,
    environmentNameDraft,
    environmentEditMode,
    environments,
    activeEnvironment,
    patchConfig,
    cancelEnvironmentEdit,
  ]);

  const removeEnvironment = useCallback(async () => {
    if (!activeEnvironment || environments.length <= 1) return;
    const ok = await confirm(`删除环境「${activeEnvironment.name}」？`, {
      title: '确认删除',
      kind: 'warning',
    });
    if (!ok) return;
    const next = environments.filter((env) => env.id !== activeEnvironment.id);
    patchConfig({
      environments: next,
      activeEnvironmentId: next[0]?.id,
    });
    cancelEnvironmentEdit();
  }, [activeEnvironment, environments, patchConfig, cancelEnvironmentEdit]);

  if (currentProjectId == null || !projectGlobalConfig) return null;

  return (
    <div
      ref={panel}
      className={cn(
        // 弹窗中由弹窗自己提供边框与滚动。
        !context && 'min-h-0 min-w-0 flex-1 overflow-auto overscroll-none rounded-lg border border-border bg-surface px-4 pb-5 pt-4'
      )}
    >
      <h3 className="text-[13.5px] font-semibold">项目全局</h3>
      <p className="truncate text-xs font-semibold text-primary" title={projectName}>
        {projectName || `项目 #${currentProjectId}`}
      </p>
      <p className="my-2 text-[11.5px] leading-normal text-muted-foreground">
        编辑后约半秒会自动写入数据库；切换侧栏标签、打开接口或历史/收藏时也会保存。当前环境的 Headers、Base URL 以及共享变量会在发送前合并，接口内同名 Header / Query / Body 优先。共享变量可用{' '}
        <code className="rounded-sm bg-surface-muted px-1 font-mono text-[11px]">{'{{变量名}}'}</code> 引用。
      </p>

      <section
        className="my-3 flex flex-col gap-2.5 rounded-lg border border-border bg-surface-subtle p-3"
        aria-label="环境配置"
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 flex-[1_1_180px]">
            <div className="text-xs font-semibold">环境配置</div>
            <div className="truncate text-[13px] text-muted-foreground">
              当前：<strong className="text-primary">{activeEnvironment?.name ?? '默认环境'}</strong>
            </div>
          </div>
          <div className="flex min-w-0 flex-[1_1_360px] flex-wrap items-center justify-end gap-2">
            <OptionSelect
              className="min-w-36 max-w-60 flex-1"
              value={activeEnvironment?.id ?? ''}
              onChange={(value) => patchConfig({ activeEnvironmentId: value })}
              options={environments.map((env) => ({ value: env.id, label: env.name }))}
              aria-label="选择环境"
            />
            <Button size="compact" onClick={beginAddEnvironment}>新建</Button>
            <Button variant="outline" size="compact" onClick={beginRenameEnvironment} disabled={!activeEnvironment}>
              重命名
            </Button>
            <Button
              variant="destructive-outline"
              size="compact"
              onClick={() => void removeEnvironment()}
              disabled={environments.length <= 1}
            >
              删除
            </Button>
          </div>
        </div>

        {environmentEditMode && (
          <div className="flex flex-wrap items-center gap-2">
            <label className={cn(fieldClass, 'flex-[1_1_240px]')}>
              <span>环境名称</span>
              <Input
                value={environmentNameDraft}
                onChange={(e) => setEnvironmentNameDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (!keyboardShortcutsEnabled || ignoreShortcut(e.nativeEvent)) return;
                  if (e.key === 'Enter') submitEnvironmentEdit();
                  if (e.key === 'Escape') cancelEnvironmentEdit();
                }}
                autoFocus
              />
            </label>
            <Button
              size="compact"
              onClick={submitEnvironmentEdit}
              disabled={!environmentNameDraft.trim()}
              aria-label={environmentEditMode === 'create' ? '确认新建环境' : '确认重命名环境'}
            >
              确认
            </Button>
            <Button variant="outline" size="compact" onClick={cancelEnvironmentEdit}>取消</Button>
          </div>
        )}

        <div className="flex flex-wrap gap-1.5" aria-label="当前环境配置摘要">
          {[
            `${environments.length} 个环境`,
            `${configuredHeaderCount} 个 Header`,
            `${configuredVariableCount} 个变量`,
            '自动保存',
          ].map((text) => (
            <Badge key={text} variant="outline" className="bg-surface-muted font-normal text-muted-foreground">
              {text}
            </Badge>
          ))}
        </div>

        <label className={fieldClass}>
          <span>Base URL</span>
          <Input
            placeholder="https://api.example.com 或 {{base_url}}"
            value={activeEnvironmentBaseUrl}
            onChange={(e) => patchActiveEnvironment({ baseUrl: e.target.value })}
          />
        </label>
      </section>

      <div className={sectionTitleClass}>全局 Headers</div>
      <KeyValueTable
        rows={headerRows}
        scope={`h-${activeEnvironment?.id}-`}
        keyPlaceholder="Header"
        valuePlaceholder="Value"
        addLabel="添加 Header"
        onChange={patchHeaderRow}
        onRemove={removeHeaderRow}
        onAdd={addHeaderRow}
      />

      <div className={sectionTitleClass}>共享变量</div>
      <KeyValueTable
        rows={variableRows}
        scope={`v-${activeEnvironment?.id}-`}
        descriptionLabel="发送到 / description"
        addLabel="添加变量"
        onChange={patchVariableRow}
        onRemove={removeVariableRow}
        onAdd={addVariableRow}
        renderDescriptionExtra={(row, i) => (
          <RowToggle
            label="发送到"
            value={row.target ?? 'body'}
            options={VARIABLE_TARGETS}
            onChange={(target) => patchVariableRow(i, { target })}
          />
        )}
      />
    </div>
  );
}
