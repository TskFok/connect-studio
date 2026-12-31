import { useEffect, useLayoutEffect, useRef } from "react";
import { toast } from "sonner";

export const REDIS_TOASTER_ID = "redis";

interface ToastProps {
  kind: "success" | "error";
  message: string;
  details?: string[];
  onClose?: () => void;
  /** 变化时重新显示并重新计时，用于内容相同的连续操作。 */
  resetKey?: unknown;
  /** 为 null 时不自动关闭。 */
  durationMs?: number | null;
}

/**
 * 把页面里的反馈状态显示成消息提示：渲染时弹出，卸载时收起，由 RedisWorkspace 挂载的 Toaster 显示。
 * 保留声明式写法是因为反馈归页面状态所有：切换连接或键会清空状态，提示随之消失。
 */
export default function Toast({ kind, message, details, onClose, resetKey, durationMs = 3000 }: ToastProps) {
  const latest = useRef({ details, onClose });
  useLayoutEffect(() => { latest.current = { details, onClose }; });
  // 正在显示的提示。内容或 resetKey 变化时原地更新它，而不是关闭后重新弹出。
  const shownId = useRef<string | number | undefined>(undefined);
  const detailsKey = details?.join("\n");

  useEffect(() => {
    // 卸载时的收起也会触发 onDismiss；只有用户关闭或到时才通知调用方，且只通知一次。
    let settled = false;
    const settle = () => {
      if (settled) return;
      settled = true;
      // 旧提示正在退场，之后的新操作须另起一条，否则会随它一起消失。
      shownId.current = undefined;
      latest.current.onClose?.();
    };
    const lines = latest.current.details;
    const id = toast[kind](
      <span role={kind === "success" ? "status" : "alert"} className="break-words">
        {message}
        {lines?.length ? (
          <ul className="mb-0 mt-1 pl-4 text-xs">
            {lines.map((line, index) => <li key={index}>{line}</li>)}
          </ul>
        ) : null}
      </span>,
      {
        id: shownId.current,
        toasterId: REDIS_TOASTER_ID,
        duration: durationMs ?? Infinity,
        closeButton: true,
        onDismiss: settle,
        onAutoClose: settle,
      },
    );
    shownId.current = id;
    return () => {
      settled = true;
      // 重新执行副作用时，紧接着以同一 id 更新会取消这次收起。
      toast.dismiss(id);
    };
  }, [kind, message, detailsKey, resetKey, durationMs]);

  return null;
}
