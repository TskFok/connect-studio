import "./setupJsdomMotion";
import "@testing-library/jest-dom/vitest";
import "@ant-design/v5-patch-for-react-19";
import { act, cleanup } from "@testing-library/react";
import { Modal, message, unstableSetRender } from "antd";
import { createRoot, type Root } from "react-dom/client";
import { afterAll, afterEach } from "vitest";

// 覆盖 @ant-design/v5-patch-for-react-19 的 setTimeout(..., 0) 延迟卸载：
// 1. 静态 Modal.confirm 在 Modal.destroyAll() 时同步卸载，避免残留到下一个用例或泄漏到 jsdom 销毁之后；
// 2. 全局 message 单例在测试文件内复用，仅在 afterAll（jsdom window 销毁前）统一卸载，
//    避免 ReferenceError: window is not defined 且不破坏后续用例的 message.* 提示。
const activeAntdRoots = new Set<{ root: Root; host: Element & { _reactRoot?: Root } }>();

unstableSetRender((node, container) => {
  const host = container as Element & { _reactRoot?: Root };
  if (!host._reactRoot) {
    host._reactRoot = createRoot(container);
  }
  const root = host._reactRoot;
  const entry = { root, host };
  activeAntdRoots.add(entry);
  root.render(node);
  return async () => {
    activeAntdRoots.delete(entry);
    if (typeof window !== "undefined") {
      try {
        root.unmount();
      } catch {
        // ignore if already unmounted
      }
    }
    delete host._reactRoot;
  };
});

afterEach(async () => {
  await act(async () => {
    Modal.destroyAll();
    message.destroy();
  });
  cleanup();
  document.querySelectorAll(".ant-modal-root").forEach((el) => {
    const parent = el.parentElement;
    if (
      parent &&
      parent.parentElement === document.body &&
      parent.children.length === 1
    ) {
      parent.remove();
    }
  });
});

afterAll(async () => {
  await act(async () => {
    Modal.destroyAll();
    message.destroy();
  });
  if (activeAntdRoots.size > 0) {
    act(() => {
      for (const entry of Array.from(activeAntdRoots)) {
        activeAntdRoots.delete(entry);
        try {
          entry.root.unmount();
        } catch {
          // ignore if already unmounted
        }
        delete entry.host._reactRoot;
      }
    });
  }
});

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

// jsdom 28 的 CSS 引擎（@asamuzakjp/dom-selector）每次 getComputedStyle 都会全量扫描
// @ant-design/cssinjs 注入的数千条 :where(...) 样式规则，导致 getByRole/findByRole 慢 50x。
// 测试环境仅需保留隐藏态相关规则（display:none / visibility:hidden），其余视觉样式对 jsdom 无意义。
if (typeof globalThis.HTMLStyleElement !== "undefined") {
  const desc = Object.getOwnPropertyDescriptor(Element.prototype, "innerHTML");
  if (desc?.set && desc.get) {
    Object.defineProperty(HTMLStyleElement.prototype, "innerHTML", {
      configurable: true,
      get() {
        return desc.get!.call(this);
      },
      set(value: string) {
        if (
          typeof value === "string" &&
          (this as HTMLStyleElement).hasAttribute("data-rc-order")
        ) {
          const kept: string[] = [];
          const regex = /([^{}@]+)\{([^{}]*)\}/g;
          let match: RegExpExecArray | null;
          while ((match = regex.exec(value)) !== null) {
            const body = match[2];
            if (
              body &&
              /(?:display\s*:\s*none|visibility\s*:\s*hidden)/i.test(body)
            ) {
              kept.push(`${match[1]}{${body}}`);
            }
          }
          desc.set!.call(this, kept.join(""));
          return;
        }
        desc.set!.call(this, value);
      },
    });
  }
}

// jsdom 对 getComputedStyle(element, pseudoElt) 只会输出 not implemented 噪声。
// AntD / rc-table 会传 pseudoElt 探测滚动条尺寸；测试里直接忽略第二参即可。
if (typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
  const originalGetComputedStyle = window.getComputedStyle.bind(window);
  window.getComputedStyle = (elt: Element, _pseudoElt?: string | null) =>
    originalGetComputedStyle(elt);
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

// Mock localStorage for zustand persist middleware
const localStorageMock = (() => {
  let store: Record<string, string> = {};
  return {
    getItem: (key: string) => (key in store ? store[key] : null),
    setItem: (key: string, value: string) => {
      store[key] = String(value);
    },
    removeItem: (key: string) => {
      delete store[key];
    },
    clear: () => {
      store = {};
    },
    get length() {
      return Object.keys(store).length;
    },
    key: (index: number) => Object.keys(store)[index] ?? null,
  };
})();

Object.defineProperty(globalThis, "localStorage", {
  value: localStorageMock,
  configurable: true,
  writable: true,
});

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
