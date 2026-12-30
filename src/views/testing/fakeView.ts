import { useEffect, useLayoutEffect, type ReactNode } from "react";
import type { WorkspaceHandle, WorkspaceHost, WorkspaceView, WorkspaceViewProps } from "../workspace";

interface FakeViewOptions {
  /** 挂载时调用一次，返回提供给外壳的操作；未指定的操作调用时会报错。 */
  handle: (host: WorkspaceHost) => Partial<WorkspaceHandle>;
  onRender?: (props: WorkspaceViewProps) => void;
  /** 与真实工作台一样在 effect 中执行，返回清理函数。 */
  effect?: () => void | (() => void);
  children?: ReactNode;
}

/** 测试外壳时代替真实工作台的组件。 */
export function fakeView({ handle, onRender, effect, children }: FakeViewOptions): WorkspaceView {
  return function FakeView(props) {
    const { host, ref } = props;
    onRender?.(props);
    useLayoutEffect(() => {
      ref(handle(host) as WorkspaceHandle);
      return () => { ref(null); };
    }, [host, ref]);
    useEffect(() => effect?.(), []);
    return children;
  };
}
