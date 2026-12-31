/** 组字中或已被处理的按键不触发快捷键。 */
export function ignoreShortcut(event: KeyboardEvent) {
  // WebKit 用 Enter 上屏候选词时 isComposing 已为 false，只能靠 229 识别。
  return event.defaultPrevented || event.isComposing || event.keyCode === 229;
}

/**
 * 当前占用键盘的弹层，存在时接口工作台的快捷键不应触发。
 *
 * 宿主弹窗（备份、命令面板）与展开的下拉列表优先，其次是绘制在最上面的工作台弹窗；
 * 其他工作台隐藏后仍留在页面上的弹窗不算。
 */
export function topDialog() {
  const host = document.querySelector('dialog[open], .mask.is-on, [role="listbox"][data-state="open"]');
  if (host) return host;
  const dialogs = document.querySelectorAll('[role="dialog"], [role="alertdialog"]');
  for (let i = dialogs.length - 1; i >= 0; i--) {
    const dialog = dialogs[i];
    if (dialog.closest('[hidden], [aria-hidden="true"], dialog:not([open]), .stage > .view:not(.is-on)')) continue;
    const style = getComputedStyle(dialog);
    if (style.display !== 'none' && style.visibility !== 'hidden') return dialog;
  }
  return null;
}
