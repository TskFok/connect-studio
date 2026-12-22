import { render } from "@testing-library/react";
import { Toaster } from "@/components/ui/toaster";
import { DB_TOASTER_ID } from "../utils/toast";

/** 单独渲染子组件的用例没有 DbWorkspace，需自行挂载提示容器才能断言消息内容。 */
export function renderToaster() {
  render(<Toaster id={DB_TOASTER_ID} theme="light" />);
}
