import { useEffect } from "react";
import { formatAsyncRejectionReason } from "../utils/errorMessage";
import { useDbWorkspaceActive } from "../workspaceContext";
import { toast } from "../utils/toast";

/**
 * 全局错误处理 Hook
 *
 * 仅在数据库工作台激活时监听未捕获错误，避免截取其他工作台的错误提示。
 */
export function useGlobalErrorHandler() {
  const workspaceActive = useDbWorkspaceActive();

  useEffect(() => {
    if (!workspaceActive) return;
    const handleError = (event: ErrorEvent) => {
      const msg = event.error?.message || event.message || "发生未知错误";
      // ResizeObserver loop 为浏览器良性警告，多由第三方库（如 Ant Design Table 虚拟滚动）触发，可安全忽略
      if (msg.includes("ResizeObserver loop")) {
        event.preventDefault();
        return false;
      }
      console.error("[全局错误]", event.error);
      toast.error(`错误: ${msg}`, { duration: 5000 });
    };

    const handleUnhandledRejection = (event: PromiseRejectionEvent) => {
      const msg = formatAsyncRejectionReason(event.reason);
      if (msg === null) {
        event.preventDefault();
        return;
      }
      console.error("[未处理的 Promise 拒绝]", event.reason);
      toast.error(`异步错误: ${msg}`, { duration: 5000 });
    };

    window.addEventListener("error", handleError);
    window.addEventListener("unhandledrejection", handleUnhandledRejection);

    return () => {
      window.removeEventListener("error", handleError);
      window.removeEventListener(
        "unhandledrejection",
        handleUnhandledRejection
      );
    };
  }, [workspaceActive]);
}
