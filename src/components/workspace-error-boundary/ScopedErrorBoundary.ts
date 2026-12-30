import { Component, createContext } from "react";

/** 当前子树所属的工作台或外壳部件名称，用于标明渲染错误的来源。 */
export const ErrorScopeContext = createContext("外壳");

/**
 * 全部错误边界的基类。React 只在根上统一报告被捕获的错误，并且只给出捕获它的边界，
 * 因此由边界携带所属工作台；没有继承本类的边界，其错误在日志中无法归属。
 */
export abstract class ScopedErrorBoundary<Props = object, State = object> extends Component<Props, State> {
  static contextType = ErrorScopeContext;
  declare context: string;

  /** 边界已自行记录错误时设为 true，统一上报会跳过，避免重复。 */
  readonly reportsOwnErrors: boolean = false;
}
