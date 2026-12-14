import { useEffect, useState } from 'react';

export function useCopyText(text: string, tab: string) {
  const [copyHint, setCopyHint] = useState(false);
  useEffect(() => setCopyHint(false), [tab, text]);
  useEffect(() => {
    if (!copyHint) return;
    const timer = window.setTimeout(() => setCopyHint(false), 2000);
    return () => window.clearTimeout(timer);
  }, [copyHint]);

  async function handleCopyClipboard() {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopyHint(true);
    } catch {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.readOnly = true;
      ta.style.cssText = 'position:fixed;left:-9999px';
      document.body.appendChild(ta);
      try {
        ta.select();
        setCopyHint(document.execCommand('copy'));
      } catch {
        // 旧 WebView 可能不支持剪贴板回退。
      } finally {
        ta.remove();
      }
    }
  }
  return { copyHint, handleCopyClipboard };
}
