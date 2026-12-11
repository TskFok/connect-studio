import { lazy, type ComponentType } from "react";

export class LazyLoadError extends Error {
  constructor(readonly original: unknown, readonly reset: () => void) {
    super("模块加载失败", { cause: original });
  }
}

export function createRetryableLazy<Props extends object>(
  load: () => Promise<{ default: ComponentType<Props> }>,
) {
  function createLazyComponent() {
    const component = lazy(async () => {
      try {
        return await load();
      } catch (error) {
        throw new LazyLoadError(error, () => {
          if (current === component) current = createLazyComponent();
        });
      }
    });
    return component;
  }

  let current = createLazyComponent();

  return function RetryableLazy(props: Props) {
    const LazyComponent = current;
    return <LazyComponent {...props} />;
  };
}
