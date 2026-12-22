import type { ReactNode } from "react";
import { toast as sonnerToast } from "sonner";

export const DB_TOASTER_ID = "db";

interface ToastOptions {
  /** 显示时长（毫秒），默认使用 sonner 的 4 秒。 */
  duration?: number;
}

type ToastType = "success" | "info" | "warning" | "error";

function show(type: ToastType) {
  return (content: ReactNode, options?: ToastOptions) => {
    sonnerToast[type](content, { ...options, toasterId: DB_TOASTER_ID });
  };
}

/** 数据库工作台的消息提示，由 DbWorkspace 挂载的 Toaster 显示。 */
export const toast = {
  success: show("success"),
  info: show("info"),
  warning: show("warning"),
  error: show("error"),
};
