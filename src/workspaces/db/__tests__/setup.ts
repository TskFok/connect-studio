import "../../../test/setupStorage";
import "../../../test/drainToasts";
import "@testing-library/jest-dom/vitest";
import { configure } from "@testing-library/dom";
import { act, cleanup } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach } from "vitest";
import { queryClient } from "../../../lib/queryClient";

// 全量并发执行时，弹窗、表单在 jsdom 下的异步渲染可能超过默认 1 秒超时。
configure({ asyncUtilTimeout: 5_000 });

afterEach(() => {
  // sonner 会把未关闭的提示重放给新挂载的 Toaster，不清理会泄漏到下一个用例。
  act(() => {
    toast.dismiss();
  });
  cleanup();
  queryClient.clear();
});

// jsdom 未实现 matchMedia；monaco-editor 创建编辑器时会用它检测高对比度等偏好。
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => undefined,
      removeListener: () => undefined,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
}

// jsdom 未实现 document.queryCommandSupported；monaco-editor 在模块加载时会调用 cut/copy/paste 探测。
if (typeof document !== "undefined" && typeof document.queryCommandSupported !== "function") {
  document.queryCommandSupported = () => false;
}

// jsdom 默认不实现 canvas 2d context；列宽自适应只需要 measureText。
if (typeof globalThis.HTMLCanvasElement !== "undefined") {
  Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
    configurable: true,
    writable: true,
    value(contextId: string) {
      if (contextId !== "2d") return null;
      return {
        canvas: this,
        font: "",
        measureText(text: string) {
          return { width: String(text ?? "").length * 7 } as TextMetrics;
        },
        clearRect() {},
        fillRect() {},
        save() {},
        restore() {},
        beginPath() {},
        closePath() {},
        moveTo() {},
        lineTo() {},
        stroke() {},
        fill() {},
      } as unknown as CanvasRenderingContext2D;
    },
  });
}

// jsdom 默认不实现 ResizeObserver；@tanstack/react-virtual 与列虚拟化 hook 都依赖它感知尺寸变化。
if (typeof (globalThis as { ResizeObserver?: unknown }).ResizeObserver === "undefined") {
  class ResizeObserverMock {
    private callback: ResizeObserverCallback;
    constructor(callback: ResizeObserverCallback) {
      this.callback = callback;
    }
    observe(target: Element): void {
      const rect: DOMRectReadOnly = (target as HTMLElement).getBoundingClientRect() as DOMRectReadOnly;
      const width = (target as HTMLElement).offsetWidth || rect.width || 0;
      const height = (target as HTMLElement).offsetHeight || rect.height || 0;
      const entry = {
        target,
        contentRect: rect,
        borderBoxSize: [{ inlineSize: width, blockSize: height }],
        contentBoxSize: [{ inlineSize: width, blockSize: height }],
        devicePixelContentBoxSize: [{ inlineSize: width, blockSize: height }],
      } as unknown as ResizeObserverEntry;
      this.callback([entry], this as unknown as ResizeObserver);
    }
    unobserve(): void {}
    disconnect(): void {}
  }
  Object.defineProperty(globalThis, "ResizeObserver", {
    value: ResizeObserverMock,
    configurable: true,
    writable: true,
  });
}

// jsdom 中 offsetWidth / offsetHeight / clientWidth / clientHeight 默认始终为 0，
// 会导致 @tanstack/react-virtual 3.14 计算出 0 个可见项。
if (typeof globalThis.HTMLElement !== "undefined") {
  const parseSize = (value: string | undefined, fallback: number): number => {
    if (!value) return fallback;
    const m = value.match(/^(\d+(?:\.\d+)?)px$/);
    if (m) return Math.round(parseFloat(m[1]!));
    return fallback;
  };
  if (
    !Object.prototype.hasOwnProperty.call(HTMLElement.prototype, "__virtualSizeStub")
  ) {
    Object.defineProperty(HTMLElement.prototype, "__virtualSizeStub", {
      value: true,
      writable: false,
    });
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
      configurable: true,
      get() {
        return parseSize((this as HTMLElement).style.width, 1024);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
      configurable: true,
      get() {
        return parseSize((this as HTMLElement).style.height, 600);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get() {
        return parseSize((this as HTMLElement).style.width, 1024);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get() {
        return parseSize((this as HTMLElement).style.height, 600);
      },
    });
  }
}
