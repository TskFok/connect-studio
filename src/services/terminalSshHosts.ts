/**
 * 终端 SSH 主机列表读取失败时展示给用户的原因。
 *
 * 后端以中文字符串返回可直接展示的原因（如终端工作台未能启动）；其他异常只给通用提示，不暴露技术细节。
 */
export function terminalSshHostsErrorMessage(error: unknown): string {
  return typeof error === "string" && error.trim()
    ? error
    : "读取终端 SSH 主机列表失败，请稍后重试。";
}
