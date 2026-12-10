// jsdom 28 在 CSSStyleDeclaration 上暴露了 WebkitAnimation/WebkitTransition 并在 window 上暴露了
// TransitionEvent，但 jsdom 不会真正派发 animationend/transitionend 事件。
// 必须在 antd / rc-motion 模块加载前移除这些前缀属性，避免 rc-motion 误判 supportTransition = true
// 导致 AntD Modal / Select / Popover / Message 永远停留在动画过渡态。
if (typeof window !== "undefined") {
  const win = window as unknown as Record<string, unknown>;
  delete win.TransitionEvent;
  delete win.AnimationEvent;
  const cssProto = window.CSSStyleDeclaration?.prototype as unknown as
    | Record<string, unknown>
    | undefined;
  if (cssProto) {
    for (const key of [
      "WebkitAnimation",
      "MozAnimation",
      "msAnimation",
      "OAnimation",
      "WebkitTransition",
      "MozTransition",
      "msTransition",
      "OTransition",
    ]) {
      try {
        delete cssProto[key];
      } catch {
        // ignore non-configurable
      }
    }
  }
}
