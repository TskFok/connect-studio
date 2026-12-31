import { useEffect, useState } from "react";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";

import { saveAppSettings } from "../../lib/tauri";
import type { AppSettings } from "../../lib/types";
import {
  normalizeSettingsError,
  validateAppSettings,
} from "./settingsState";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { cn } from "@/lib/utils";
import { eyebrowClass, formActionsClass, pageDescriptionClass, pageHeadingClass, panelClass, panelHeadingClass } from "../../components/classNames";

interface SettingsPageProps {
  settings: AppSettings;
  onSaved(settings: AppSettings): void;
}

export function SettingsPage({ settings, onSaved }: SettingsPageProps) {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [saving, setSaving] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);

  useEffect(() => {
    setDraft(settings);
  }, [settings]);

  const handleSave = async () => {
    const validationError = validateAppSettings(draft);
    if (validationError) {
      setError(validationError);
      return;
    }

    setSaving(true);
    setError(null);
    try {
      const saved = await saveAppSettings(draft);
      onSaved(saved);
      setDraft(saved);
    } catch (caught) {
      setError(normalizeSettingsError(caught).message);
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="flex min-w-0 flex-col gap-3.5" aria-labelledby="settings-page-title">
      <div className={pageHeadingClass}>
        <div>
          <p className={eyebrowClass}>APPLICATION SETTINGS</p>
          <h2 id="settings-page-title">设置</h2>
          <p className={pageDescriptionClass}>调整主题、结果展示和本地 Redis 工作区偏好。</p>
        </div>
      </div>

      {error ? <Toast kind="error" message={error} resetKey={errorToken} onClose={() => setError(null)} /> : null}

      <div className="grid grid-cols-2 gap-3">
        <section className={cn(panelClass, "grid content-start gap-4")} aria-labelledby="appearance-settings-title">
          <div className={panelHeadingClass}>
            <div>
              <p className={eyebrowClass}>APPEARANCE</p>
              <h2 id="appearance-settings-title">外观与结果</h2>
            </div>
          </div>
          <FormField label="主题">
            {(control) => (
              <OptionSelect
                {...control}
                aria-label="主题"
                value={draft.theme}
                onChange={(value) => setDraft((current) => ({
                    ...current,
                    theme: value as AppSettings["theme"],
                  }))}
                options={[
                  { value: "system", label: "跟随系统" },
                  { value: "light", label: "浅色" },
                  { value: "dark", label: "深色" },
                ]}
              />
            )}
          </FormField>
          <FormField label="结果格式">
            {(control) => (
              <OptionSelect
                {...control}
                aria-label="结果格式"
                value={draft.result_format}
                onChange={(value) => setDraft((current) => ({
                    ...current,
                    result_format: value as AppSettings["result_format"],
                  }))}
                options={[
                  { value: "raw", label: "Raw" },
                  { value: "text", label: "Text" },
                  { value: "json", label: "JSON" },
                ]}
              />
            )}
          </FormField>
        </section>

        <section className={cn(panelClass, "grid content-start gap-4")} aria-labelledby="workspace-settings-title">
          <div className={panelHeadingClass}>
            <div>
              <p className={eyebrowClass}>WORKSPACE</p>
              <h2 id="workspace-settings-title">工作区偏好</h2>
            </div>
          </div>
          <FormField label="每次扫描数量" hint={<>Browser 每批 SCAN 的工作量提示，范围为 10 到 10000；全部扫描完成后统一展示，不限制最终键数量。</>}>
            {(control) => (
              <Input
                {...control}
                size="compact"
                aria-label="每次扫描数量"
                type="number"
                min={10}
                max={10000}
                step={10}
                value={draft.scan_count}
                onChange={(event) =>
                  setDraft((current) => ({
                    ...current,
                    scan_count: Number(event.target.value),
                  }))
                }
              />
            )}
          </FormField>
          <Checkbox
            aria-label="批量命令遇错后继续"
            checked={draft.continue_on_error}
            onChange={(event) =>
              setDraft((current) => ({
                ...current,
                continue_on_error: event.target.checked,
              }))
            }
            className="text-xs"
          >
            批量命令遇错后继续
          </Checkbox>
        </section>
      </div>

      <div className={cn(formActionsClass, "mt-5 justify-end")}>
        <Button
          size="compact"
          disabled={saving}
          onClick={() => void handleSave()}
        >
          保存设置
        </Button>
      </div>
    </section>
  );
}

export default SettingsPage;
