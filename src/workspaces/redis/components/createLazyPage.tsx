import { useEffect, useState, type ComponentType } from "react";
import { reportWorkspaceError } from "../../../components/workspace-error-boundary/renderErrors";
import { Button } from "@/components/ui/button";
import { errorNoticeClass, statusNoticeClass } from "./classNames";

/**
 * 首次渲染时才加载页面模块，加载过的页面再次打开时直接渲染。
 * `active={false}` 表示页面保持挂载但不可见，此时不显示加载与失败提示。
 *
 * 不使用 React.lazy：React 19 显示 Suspense 占位后会等约 300 ms 才展示内容，
 * 而本地分包只需几毫秒，每个页面首次打开都会因此变慢。
 */
export function createLazyPage<Props extends object>(
  load: () => Promise<{ default: ComponentType<Props> }>,
  label: string,
) {
  let loadedPage: ComponentType<Props> | null = null;

  return function LazyPage(props: Props & { active?: boolean }) {
    const [status, setStatus] = useState<"loading" | "loaded" | "failed">(
      loadedPage ? "loaded" : "loading",
    );

    useEffect(() => {
      if (status !== "loading") return;
      let mounted = true;
      load().then(
        (module) => {
          loadedPage = module.default;
          if (mounted) setStatus("loaded");
        },
        (error: unknown) => {
          reportWorkspaceError("Redis", "caught", error);
          if (mounted) setStatus("failed");
        },
      );
      return () => {
        mounted = false;
      };
    }, [status]);

    const Page = loadedPage;
    if (Page) return <Page {...props} />;
    if (props.active === false) return null;
    if (status === "failed") {
      return (
        <div role="alert" className={errorNoticeClass}>
          <p className="mb-2 mt-0">{label} 页面加载失败。</p>
          <Button
            variant="outline"
            size="compact"
            onClick={() => setStatus("loading")}
          >
            重试
          </Button>
        </div>
      );
    }
    return (
      <p role="status" className={statusNoticeClass}>
        正在加载 {label}…
      </p>
    );
  };
}
