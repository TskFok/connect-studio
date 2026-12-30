import type { SecretInput, SecretStatus } from "../../../../ipc/bindings";

/** 表单中一项凭据的编辑状态。已保存的原文不会传到前端，因此只有是否已保存。 */
export interface SecretDraft {
  saved: boolean;
  /** 用户要求清空已保存的凭据；只在 `saved` 时有意义。 */
  cleared: boolean;
  /** 用户新输入的内容。 */
  value: string;
}

export function secretDraft(status?: SecretStatus): SecretDraft {
  return { saved: status === "saved", cleared: false, value: "" };
}

/** 转为提交给后端的意图：留空即保留，只有明确要求时才清空已保存的凭据。 */
export function secretInput(draft: SecretDraft): SecretInput {
  if (draft.saved && draft.cleared) return { action: "clear" };
  if (draft.value) return { action: "set", value: draft.value };
  return { action: draft.saved ? "keep" : "clear" };
}
