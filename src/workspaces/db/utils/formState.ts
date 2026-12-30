import type { ChangeEvent } from "react";
import { readSafeInputValue } from "../../../utils/safeInput";

export type FormErrors<T> = Partial<Record<keyof T, string>>;

type StringField<T> = {
  [K in keyof T]: T[K] extends string ? K : never;
}[keyof T];

/** 把表单里的一个字符串字段绑定到输入框，并把弯引号还原为直引号。 */
export function bindTextField<T>(
  values: T,
  field: StringField<T>,
  onChange: (patch: Partial<T>) => void
) {
  return {
    value: values[field] as string,
    onChange: (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) =>
      onChange({ [field]: readSafeInputValue(event.target) } as Partial<T>),
  };
}

/** 数据库对象名：字母、数字、下划线，且不以数字开头。 */
export function isObjectName(value: string): boolean {
  return /^[a-zA-Z_][a-zA-Z0-9_]*$/.test(value);
}
