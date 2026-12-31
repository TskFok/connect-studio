import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import {
  bindTextField,
  isObjectName,
  type FormErrors,
} from "../../utils/formState";
import { OptionSelect } from "@/components/ui/option-select";

/** 常用 MySQL 字符集及其排序规则，首项为默认值。 */
const CHARSET_COLLATIONS: Record<string, string[]> = {
  utf8mb4: [
    "utf8mb4_general_ci",
    "utf8mb4_unicode_ci",
    "utf8mb4_bin",
    "utf8mb4_0900_ai_ci",
    "utf8mb4_0900_as_cs",
    "utf8mb4_unicode_520_ci",
  ],
  utf8: ["utf8_general_ci", "utf8_unicode_ci", "utf8_bin"],
  latin1: ["latin1_swedish_ci", "latin1_general_ci", "latin1_bin"],
  gbk: ["gbk_chinese_ci", "gbk_bin"],
  gb2312: ["gb2312_chinese_ci", "gb2312_bin"],
  ascii: ["ascii_general_ci", "ascii_bin"],
  binary: ["binary"],
};

const toOptions = (values: string[]) =>
  values.map((value) => ({ value, label: value }));

const CHARSET_OPTIONS = toOptions(Object.keys(CHARSET_COLLATIONS));

export interface DatabaseFormValues {
  name: string;
  character_set: string;
  collation: string;
}

/** 字符集及其默认排序规则。 */
export function charsetDefaults(characterSet: string) {
  return {
    character_set: characterSet,
    collation: CHARSET_COLLATIONS[characterSet]?.[0] ?? "",
  };
}

export function validateDatabaseForm(
  values: DatabaseFormValues,
  noun: string,
  showCharset: boolean
): FormErrors<DatabaseFormValues> {
  const name = values.name.trim();
  return {
    name: !name
      ? `请输入${noun}名称`
      : isObjectName(name)
        ? undefined
        : `${noun}名称只能包含字母、数字和下划线，且不能以数字开头`,
    ...(showCharset
      ? {
          character_set: values.character_set ? undefined : "请选择字符集",
          collation: values.collation ? undefined : "请选择排序规则",
        }
      : {}),
  };
}

/** 新建与编辑数据库（schema）共用的表单字段。 */
export function DatabaseFormFields({
  noun,
  showCharset,
  namePlaceholder,
  values,
  errors,
  onChange,
}: {
  noun: string;
  showCharset: boolean;
  namePlaceholder: string;
  values: DatabaseFormValues;
  errors: FormErrors<DatabaseFormValues>;
  onChange: (patch: Partial<DatabaseFormValues>) => void;
}) {
  return (
    <div className="flex flex-col gap-4">
      <FormField label={`${noun}名称`} required error={errors.name}>
        {(control) => (
          <Input
            {...control}
            size="compact"
            placeholder={namePlaceholder}
            {...bindTextField(values, "name", onChange)}
          />
        )}
      </FormField>
      {showCharset ? (
        <>
          <FormField label="字符集" required error={errors.character_set}>
            {(control) => (
              <OptionSelect
                {...control}
                value={values.character_set}
                onChange={(value) => onChange(charsetDefaults(value))}
                options={CHARSET_OPTIONS}
                placeholder="请选择字符集"
              />
            )}
          </FormField>
          <FormField label="排序规则" required error={errors.collation}>
            {(control) => (
              <OptionSelect
                {...control}
                value={values.collation}
                onChange={(collation) => onChange({ collation })}
                options={toOptions(
                  CHARSET_COLLATIONS[values.character_set] ?? []
                )}
                placeholder="请先选择字符集"
                disabled={!values.character_set}
              />
            )}
          </FormField>
        </>
      ) : null}
    </div>
  );
}
