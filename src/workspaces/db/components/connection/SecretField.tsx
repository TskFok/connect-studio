import { PasswordInput } from "@/components/ui/password-input";
import { ConnectionEditorField } from "../../../../components/connection-editor/ConnectionEditor";
import { readSafeInputValue } from "../../utils/safeInputUtils";
import type { SecretDraft } from "./secretDraft";

interface SecretFieldProps {
  label: string;
  /** “清空”选项的文字；同一表单有多项凭据，须写明是哪一项。 */
  clearLabel: string;
  placeholder: string;
  draft: SecretDraft;
  onChange: (draft: SecretDraft) => void;
}

/** 密码输入项。已保存的密码不显示原文，可以保留、替换或清空。 */
export function SecretField({
  label,
  clearLabel,
  placeholder,
  draft,
  onChange,
}: SecretFieldProps) {
  const clearing = draft.saved && draft.cleared;
  return (
    <ConnectionEditorField
      label={label}
      hint={
        draft.saved
          ? "已保存，不显示原文。留空保持不变，输入新内容则替换。"
          : undefined
      }
    >
      {(control) => (
        <>
          <PasswordInput
            {...control}
            value={draft.value}
            onChange={(event) =>
              onChange({ ...draft, value: readSafeInputValue(event.target) })
            }
            disabled={clearing}
            placeholder={
              clearing
                ? "保存后清空"
                : draft.saved
                  ? "已保存，留空保持不变"
                  : placeholder
            }
          />
          {draft.saved ? (
            <label className="cs-conn-check">
              <input
                type="checkbox"
                checked={draft.cleared}
                onChange={(event) =>
                  onChange({
                    ...draft,
                    cleared: event.target.checked,
                    value: "",
                  })
                }
              />
              {clearLabel}
            </label>
          ) : null}
        </>
      )}
    </ConnectionEditorField>
  );
}
