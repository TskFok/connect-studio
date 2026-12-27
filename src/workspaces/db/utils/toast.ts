import type { ReactNode } from "react";
import { toast as sonnerToast } from "sonner";

export const DB_TOASTER_ID = "db";

interface ToastOptions {
  /** 显示时长（毫秒），默认使用 sonner 的 4 秒。 */
  duration?: number;
  /** 相同 id 的提示只显示一条，再次触发时更新原有提示。 */
  id?: string;
  /** 显示关闭按钮，供不会自动消失的提示使用。 */
  closeButton?: boolean;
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
  dismiss: (id: string) => {
    sonnerToast.dismiss(id);
  },
};
