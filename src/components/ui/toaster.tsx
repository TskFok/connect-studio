import { Toaster as SonnerToaster } from "sonner";

export interface ToasterProps {
  /** 设置后只显示发往该 id 的提示；未设置时只显示没有指定 `toasterId` 的提示。 */
  id?: string;
  theme: "light" | "dark";
}

/** 消息提示的显示容器。各工作台是独立的 React root，各自挂载一个，并用 id 区分归属。 */
export function Toaster({ id, theme }: ToasterProps) {
  return (
    <SonnerToaster
      id={id}
      theme={theme}
      richColors
      position="top-right"
      toastOptions={{ closeButtonAriaLabel: "关闭提示" }}
    />
  );
}
