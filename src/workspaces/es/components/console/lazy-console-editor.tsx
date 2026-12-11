import { Suspense, type ReactElement } from "react";
import { createRetryableLazy } from "../../lib/retryable-lazy";
import { PageLoadBoundary } from "../page-load-boundary";
import type { ConsoleEditorProps } from "./console-editor";

const ConsoleEditor = createRetryableLazy(async () => ({
  default: (await import("./console-editor")).ConsoleEditor,
}));

export function LazyConsoleEditor(props: ConsoleEditorProps): ReactElement {
  return (
    <PageLoadBoundary pathname="/console" editorHeight={props.height ?? "100%"}>
      <Suspense fallback={<div className="min-h-0 w-full" style={{ height: props.height ?? "100%" }} role="status" aria-label="正在加载编辑器" />}>
        <ConsoleEditor {...props} />
      </Suspense>
    </PageLoadBoundary>
  );
}
