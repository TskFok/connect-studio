import { useEffect, useId, useMemo, useRef, useState } from "react";
import { ArrowRight, Loader2 } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDataTaskStore } from "../../stores/dataTaskStore";
import { listCompareDatabases } from "../../services/tauriCommands";
import {
  dataTaskErrorMessage,
  getDataTaskCapabilities,
} from "../../services/dataTasks";
import {
  availableDataTaskModes,
  dataTaskModeLabels,
  defaultDataTaskMappings,
} from "../../utils/dataTaskCapabilities";
import type {
  ColumnMapping,
  DataEndpoint,
  DataTaskCapabilities,
  DataTaskKind,
  DataTaskRequest,
  DataTaskMode,
  DataTaskSeed,
  TableMapping,
} from "../../types/dataTasks";
import { readSafeInputValue } from "../../../../utils/safeInput";
import { OptionSelect } from "@/components/ui/option-select";
import { SearchableSelect } from "../common/SearchableSelect";
import { TaskSection } from "./TaskSection";

/** 向导中尚未提交的配置；面板关闭时向导会卸载，由面板保存以便重开后恢复。 */
export interface DataTaskDraft
  extends Omit<DataTaskRequest, "protocol_version"> {
  step: number;
  /** 映射所对应的源与目标；与当前端点不一致时需重新生成映射。 */
  mappedEndpoints: string | null;
}

const MAX_MAPPINGS = 100;
const STEPS = ["源与目标", "表与字段映射", "模式与预检"];

export function endpointsKey(source: DataEndpoint, target: DataEndpoint) {
  return JSON.stringify([source, target]);
}

export interface DataTaskWizardProps {
  kind: DataTaskKind;
  seed?: DataTaskSeed;
  initialDraft?: DataTaskDraft;
  onDraftChange?: (draft: DataTaskDraft) => void;
  onStarted: (taskId: string) => void;
  onInvalidate?: () => void;
  disabled?: boolean;
}
export function DataTaskWizard({
  kind,
  seed,
  initialDraft,
  onDraftChange,
  onStarted,
  onInvalidate,
  disabled = false,
}: DataTaskWizardProps) {
  const saved = useConnectionStore((state) => state.savedConnections);
  const busy = useDataTaskStore((state) => state.busy);
  const [source, setSource] = useState<DataEndpoint>(
    initialDraft?.source ??
      seed?.source ?? { saved_connection_id: "", database: "" }
  );
  const [target, setTarget] = useState<DataEndpoint>(
    initialDraft?.target ?? {
      saved_connection_id: "",
      database: "",
    }
  );
  const [databases, setDatabases] = useState<{
    source: string[];
    target: string[];
  }>({ source: [], target: [] });
  const [mappings, setMappings] = useState<TableMapping[]>(
    initialDraft?.mappings ??
      (seed?.tables ?? []).map((table) => ({
        source_table: table,
        target_table: table,
        columns: [{ source_column: "", target_column: "" }],
      }))
  );
  const [mode, setMode] = useState<DataTaskMode>(
    initialDraft?.mode ?? (kind === "row_sync" ? "merge" : "append")
  );
  const [capabilities, setCapabilities] = useState<DataTaskCapabilities | null>(
    null
  );
  const [error, setError] = useState<string | null>(null);
  const [step, setStep] = useState(initialDraft?.step ?? 0);
  const mappingEndpoints = useRef<string | null>(
    initialDraft?.mappedEndpoints ?? null
  );
  const listId = useId();
  const previousConfigs = useRef("");
  const previousEndpointIds = useRef("");
  const endpointIds = JSON.stringify([
    source.saved_connection_id,
    target.saved_connection_id,
  ]);
  const selectedSeedTables = JSON.stringify(seed?.tables ?? []);
  const selectedConfigs = JSON.stringify(
    saved.filter((c) =>
      [source.saved_connection_id, target.saved_connection_id].includes(
        c.id ?? ""
      )
    )
  );
  useEffect(() => {
    if (
      previousEndpointIds.current === endpointIds &&
      previousConfigs.current &&
      previousConfigs.current !== selectedConfigs
    ) {
      setError("保存连接已变更，旧预览已作废，请重新预检");
      onInvalidate?.();
    }
    previousConfigs.current = selectedConfigs;
    previousEndpointIds.current = endpointIds;
  }, [selectedConfigs, endpointIds, onInvalidate]);
  useEffect(() => {
    let current = true;
    if (!source.saved_connection_id) return;
    void listCompareDatabases(source.saved_connection_id)
      .then((values) => {
        if (current) setDatabases((d) => ({ ...d, source: values }));
      })
      .catch((e) => {
        if (current) setError(dataTaskErrorMessage(e));
      });
    return () => {
      current = false;
    };
  }, [source.saved_connection_id]);
  useEffect(() => {
    let current = true;
    if (!target.saved_connection_id) return;
    void listCompareDatabases(target.saved_connection_id)
      .then((values) => {
        if (current) setDatabases((d) => ({ ...d, target: values }));
      })
      .catch((e) => {
        if (current) setError(dataTaskErrorMessage(e));
      });
    return () => {
      current = false;
    };
  }, [target.saved_connection_id]);
  useEffect(() => {
    let current = true;
    setCapabilities(null);
    if (
      source.database &&
      target.database &&
      source.saved_connection_id &&
      target.saved_connection_id
    ) {
      void getDataTaskCapabilities(source, target)
        .then((value) => {
          if (current) {
            setCapabilities(value);
            const endpoints = endpointsKey(source, target);
            if (mappingEndpoints.current !== endpoints) {
              const selected = JSON.parse(selectedSeedTables) as string[];
              const defaults = selected.length
                ? defaultDataTaskMappings(value, selected)
                : [];
              setMappings(defaults.length <= MAX_MAPPINGS ? defaults : []);
              mappingEndpoints.current = endpoints;
            }
          }
        })
        .catch((e) => {
          if (current) setError(dataTaskErrorMessage(e));
        });
    }
    return () => {
      current = false;
    };
  }, [source, target, selectedConfigs, selectedSeedTables]);
  useEffect(() => {
    onDraftChange?.({
      kind,
      source,
      target,
      mappings,
      mode,
      step,
      mappedEndpoints: mappingEndpoints.current,
    });
  }, [kind, source, target, mappings, mode, step, onDraftChange]);
  const modes = availableDataTaskModes(capabilities, kind);
  const mappingValid = useMemo(
    () =>
      mappings.length > 0 &&
      mappings.length <= MAX_MAPPINGS &&
      new Set(mappings.map((m) => m.target_table)).size === mappings.length &&
      mappings.every(
        (m) =>
          m.source_table.trim() &&
          m.target_table.trim() &&
          m.columns.length &&
          new Set(m.columns.map((c) => c.source_column)).size ===
            m.columns.length &&
          new Set(m.columns.map((c) => c.target_column)).size ===
            m.columns.length &&
          m.columns.every(
            (c) => c.source_column.trim() && c.target_column.trim()
          )
      ),
    [mappings]
  );
  const changed = () => {
    setError(null);
    onInvalidate?.();
  };
  const updateMapping = (index: number, value: Partial<TableMapping>) => {
    changed();
    setMappings((items) =>
      items.map((m, i) => (i === index ? { ...m, ...value } : m))
    );
  };
  const updateColumn = (
    index: number,
    columnIndex: number,
    value: Partial<ColumnMapping>
  ) =>
    updateMapping(index, {
      columns: mappings[index]!.columns.map((column, i) =>
        i === columnIndex ? { ...column, ...value } : column
      ),
    });
  const sourceTables = mappings
    .map((mapping) => mapping.source_table)
    .filter(Boolean);
  /** 选中源表时按同名匹配目标表和字段；取消时移除它的映射。未填写源表的空行一并清掉。 */
  const toggleSourceTable = (
    available: DataTaskCapabilities,
    table: string
  ) => {
    changed();
    const filled = mappings.filter((mapping) => mapping.source_table);
    setMappings(
      sourceTables.includes(table)
        ? filled.filter((mapping) => mapping.source_table !== table)
        : [
            ...filled,
            defaultDataTaskMappings(available, [table])[0] ?? {
              source_table: table,
              target_table: table,
              columns: [],
            },
          ]
    );
  };
  const start = async () => {
    setError(null);
    try {
      onStarted(
        await useDataTaskStore.getState().startPreview({
          protocol_version: 1,
          kind,
          source,
          target,
          mappings,
          mode,
        })
      );
    } catch (e) {
      setError(dataTaskErrorMessage(e));
    }
  };
  return (
    <div className="flex flex-col gap-3">
      <Alert title="目标物理表必须已存在；建表和改表请使用数据库结构同步。执行使用预览冻结的源快照。" />
      <WizardSteps current={step} />
      <fieldset
        className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0"
        disabled={disabled || busy}
      >
        {step === 0 && (
          <div className="grid gap-3 sm:grid-cols-2">
            {(["source", "target"] as const).map((side) => {
              const endpoint = side === "source" ? source : target;
              const update = side === "source" ? setSource : setTarget;
              const label = side === "source" ? "源端" : "目标端";
              return (
                <TaskSection key={side} title={label}>
                  <FormField label={`${label}保存连接`}>
                    {(control) => (
                      <OptionSelect
                        {...control}
                        value={endpoint.saved_connection_id}
                        options={saved.flatMap(({ id, name }) =>
                          id ? [{ value: id, label: name }] : []
                        )}
                        onChange={(id) => {
                          changed();
                          update({ saved_connection_id: id, database: "" });
                        }}
                      />
                    )}
                  </FormField>
                  <FormField label={`${label}数据库 / schema`}>
                    {(control) => (
                      <SearchableSelect
                        {...control}
                        values={endpoint.database ? [endpoint.database] : []}
                        options={databases[side]}
                        onSelect={(database) => {
                          changed();
                          update({ ...endpoint, database });
                        }}
                      />
                    )}
                  </FormField>
                </TaskSection>
              );
            })}
          </div>
        )}
        {step === 1 && (
          <>
            <Alert title="请选择需要同步或传输的源表，选中后自动匹配同名目标表和字段，可继续调整表与字段映射。" />
            {!!capabilities?.source_tables.length && (
              <SearchableSelect
                multiple
                aria-label="选择源表"
                placeholder={`选择源表（最多 ${MAX_MAPPINGS} 张）`}
                full={sourceTables.length >= MAX_MAPPINGS}
                values={sourceTables}
                options={capabilities.source_tables.map(({ table }) => table)}
                onSelect={(table) => toggleSourceTable(capabilities, table)}
              />
            )}
            <SuggestionList
              id={`${listId}-source`}
              values={capabilities?.source_tables.map(({ table }) => table)}
            />
            <SuggestionList
              id={`${listId}-target`}
              values={capabilities?.target_tables.map(({ table }) => table)}
            />
            {mappings.map((mapping, index) => (
              <TaskSection
                key={index}
                title={`表映射 ${index + 1}`}
                extra={
                  <Button
                    variant="outline"
                    size="compact-sm"
                    onClick={() => {
                      changed();
                      setMappings((items) =>
                        items.filter((_, i) => i !== index)
                      );
                    }}
                  >
                    移除表
                  </Button>
                }
              >
                <SuggestionList
                  id={`${listId}-source-${index}`}
                  values={
                    capabilities?.source_tables.find(
                      ({ table }) => table === mapping.source_table
                    )?.columns
                  }
                />
                <SuggestionList
                  id={`${listId}-target-${index}`}
                  values={
                    capabilities?.target_tables.find(
                      ({ table }) => table === mapping.target_table
                    )?.columns
                  }
                />
                <div className="flex items-center gap-2">
                  <SuggestInput
                    list={`${listId}-source`}
                    aria-label={`源表 ${index + 1}`}
                    placeholder="源表"
                    value={mapping.source_table}
                    onChange={(value) =>
                      updateMapping(index, { source_table: value })
                    }
                  />
                  <MappingArrow />
                  <SuggestInput
                    list={`${listId}-target`}
                    aria-label={`目标表 ${index + 1}`}
                    placeholder="已存在的目标表"
                    value={mapping.target_table}
                    onChange={(value) =>
                      updateMapping(index, { target_table: value })
                    }
                  />
                </div>
                {mapping.columns.map((column, columnIndex) => (
                  <div key={columnIndex} className="flex items-center gap-2">
                    <SuggestInput
                      list={`${listId}-source-${index}`}
                      aria-label={`源字段 ${index + 1}-${columnIndex + 1}`}
                      placeholder="源字段"
                      value={column.source_column}
                      onChange={(value) =>
                        updateColumn(index, columnIndex, {
                          source_column: value,
                        })
                      }
                    />
                    <MappingArrow />
                    <SuggestInput
                      list={`${listId}-target-${index}`}
                      aria-label={`目标字段 ${index + 1}-${columnIndex + 1}`}
                      placeholder="目标字段"
                      value={column.target_column}
                      onChange={(value) =>
                        updateColumn(index, columnIndex, {
                          target_column: value,
                        })
                      }
                    />
                    <Button
                      variant="outline"
                      size="compact"
                      onClick={() =>
                        updateMapping(index, {
                          columns: mapping.columns.filter(
                            (_, i) => i !== columnIndex
                          ),
                        })
                      }
                    >
                      移除
                    </Button>
                  </div>
                ))}
                <Button
                  variant="outline"
                  size="compact-sm"
                  className="self-start"
                  onClick={() =>
                    updateMapping(index, {
                      columns: [
                        ...mapping.columns,
                        { source_column: "", target_column: "" },
                      ],
                    })
                  }
                >
                  添加字段映射
                </Button>
              </TaskSection>
            ))}
            <Button
              variant="outline"
              size="compact"
              className="self-start"
              disabled={mappings.length >= MAX_MAPPINGS}
              onClick={() => {
                changed();
                setMappings((items) => [
                  ...items,
                  {
                    source_table: "",
                    target_table: "",
                    columns: [{ source_column: "", target_column: "" }],
                  },
                ]);
              }}
            >
              添加表映射
            </Button>
          </>
        )}
        {step === 2 && (
          <FormField label="执行模式" className="max-w-sm">
            {(control) => (
              <OptionSelect
                {...control}
                value={mode}
                options={(kind === "row_sync"
                  ? (["merge", "mirror"] as const)
                  : (["append", "replace"] as const)
                ).map((value) => ({
                  value,
                  label: dataTaskModeLabels[value],
                  disabled: !modes.includes(value),
                }))}
                onChange={(value) => {
                  changed();
                  setMode(value as DataTaskMode);
                }}
              />
            )}
          </FormField>
        )}
        {capabilities?.blockers.map((blocker, i) => (
          <Alert
            key={i}
            variant="warning"
            title={`${blocker.table ? `${blocker.table}：` : ""}${blocker.message}`}
          />
        ))}
        {error && <Alert variant="destructive" title={error} />}
        <div className="flex gap-2">
          {step > 0 && (
            <Button variant="outline" onClick={() => setStep((s) => s - 1)}>
              上一步
            </Button>
          )}
          {step < 2 && (
            <Button
              variant="outline"
              disabled={
                step === 0
                  ? !(source.database && target.database)
                  : !mappingValid
              }
              onClick={() => setStep((s) => s + 1)}
            >
              下一步
            </Button>
          )}
          <Button
            disabled={
              step !== 2 ||
              !mappingValid ||
              !modes.includes(mode) ||
              !!capabilities?.blockers.length
            }
            onClick={() => void start()}
          >
            {busy ? <Loader2 className="animate-spin" /> : null}
            预检并读取快照
          </Button>
        </div>
      </fieldset>
    </div>
  );
}

function WizardSteps({ current }: { current: number }) {
  return (
    <ol className="m-0 flex list-none flex-wrap items-center gap-x-6 gap-y-2 p-0">
      {STEPS.map((title, index) => (
        <li
          key={title}
          aria-current={index === current ? "step" : undefined}
          className={cn(
            "flex items-center gap-2",
            index === current
              ? "font-semibold text-foreground"
              : "text-muted-foreground"
          )}
        >
          <span
            className={cn(
              "inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-solid border-border text-xs",
              index < current && "border-primary text-primary",
              index === current &&
                "border-primary bg-primary text-solid-foreground"
            )}
          >
            {index + 1}
          </span>
          {title}
        </li>
      ))}
    </ol>
  );
}

function MappingArrow() {
  return (
    <ArrowRight
      className="h-4 w-4 shrink-0 text-muted-foreground"
      aria-hidden="true"
    />
  );
}

function SuggestionList({ id, values }: { id: string; values?: string[] }) {
  return (
    <datalist id={id}>
      {values?.map((value) => (
        <option key={value} value={value} />
      ))}
    </datalist>
  );
}

/** 可自由输入、并从 `list` 对应的候选项中选择的输入框。 */
function SuggestInput({
  onChange,
  ...props
}: {
  list: string;
  "aria-label": string;
  placeholder: string;
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <Input
      {...props}
      size="compact"
      className="flex-1"
      onChange={(event) => onChange(readSafeInputValue(event.target))}
    />
  );
}
