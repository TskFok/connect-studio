import { Suspense, lazy } from "react";
import { Loader2 } from "lucide-react";
import type { SqlEditorProps } from "./SqlEditor";

// 懒加载 SqlEditor：其依赖的 monaco-editor 体积较大（数 MB），
// 用户未打开 SQL 标签时无需加载，显著减小首屏成本。
const SqlEditorInner = lazy(() =>
  import("./SqlEditor").then((m) => ({ default: m.SqlEditor }))
);

const fallback = (
  <div
    role="status"
    aria-label="正在加载 SQL 编辑器"
    className="flex h-full min-h-[200px] items-center justify-center"
  >
    <Loader2 className="h-5 w-5 animate-spin text-primary" />
  </div>
);

export function SqlEditor(props: SqlEditorProps) {
  return (
    <Suspense fallback={fallback}>
      <SqlEditorInner {...props} />
    </Suspense>
  );
}
