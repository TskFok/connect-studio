import { createContext } from "react";

/**
 * 所在工作台当前是否显示，由外壳提供；单独渲染时视为显示。
 * 工作台隐藏后仍保持挂载，其中的弹窗据此退出全局的弹层顺序。
 */
export const WorkspaceVisibleContext = createContext(true);
