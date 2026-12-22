/**
 * 将 macOS 智能引号（弯引号）还原为直引号，
 * 防止连续输入 "" 时第一个 " 被系统替换为 \u201C。
 */
export function sanitizeQuotes(value: string): string {
  return value.replace(/[\u201C\u201D]/g, '"').replace(/[\u2018\u2019]/g, "'");
}

/** 读取输入框的值；含弯引号时就地还原为直引号，并保持光标位置。 */
export function readSafeInputValue(
  target: HTMLInputElement | HTMLTextAreaElement
): string {
  const sanitized = sanitizeQuotes(target.value);
  if (sanitized !== target.value) {
    const cursor = target.selectionStart;
    target.value = sanitized;
    if (cursor !== null) target.setSelectionRange(cursor, cursor);
  }
  return sanitized;
}
