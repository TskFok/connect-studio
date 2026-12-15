import { Children, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

type ScrollRef = {
  current: { scrollTop: number };
};

async function importMainLayoutForRoute(
  pathname: string,
  mainScrollRef: ScrollRef,
  fileTransferScrollRef: ScrollRef
) {
  vi.resetModules();
  vi.doMock("react", async () => {
    const actual = await vi.importActual<typeof import("react")>("react");
    const refs = [mainScrollRef, fileTransferScrollRef];

    return {
      ...actual,
      useLayoutEffect: (effect: () => void) => effect(),
      useEffect: () => {},
      useState: (initial: unknown) => [typeof initial === "function" ? initial() : initial, () => {}],
      useRef: () => {
        const ref = refs.shift();
        if (!ref) throw new Error("Unexpected useRef call");
        return ref;
      },
    };
  });
  vi.doMock("react-router-dom", () => ({
    Outlet: () => null,
    useLocation: () => ({ pathname }),
  }));
  vi.doMock("./Sidebar", () => ({
    Sidebar: () => null,
  }));
  vi.doMock("@terminal/components/ui/tooltip", () => ({
    TooltipProvider: ({ children }: { children: React.ReactNode }) => children,
  }));
  vi.doMock("@terminal/pages/TerminalPage", () => ({
    TerminalPage: () => null,
  }));
  vi.doMock("@terminal/pages/FileTransferWorkspace", () => ({
    FileTransferWorkspace: () => null,
  }));

  return import("./MainLayout");
}

type AnyPropsElement = ReactElement<{
  children?: React.ReactNode;
  className?: string;
}>;

function getPersistentWorkspaceMains(layout: AnyPropsElement): {
  terminalMain: AnyPropsElement;
  workspaceMain: AnyPropsElement;
} {
  const appShell = layout.props.children as AnyPropsElement;
  const contentColumn = Children.toArray(appShell.props.children)[1] as AnyPropsElement;
  const contentChildren = Children.toArray(contentColumn.props.children);

  return {
    terminalMain: contentChildren.at(-2) as AnyPropsElement,
    workspaceMain: contentChildren.at(-1) as AnyPropsElement,
  };
}

function getElementRef(element: ReactElement): unknown {
  return (element as ReactElement & { ref?: unknown }).ref;
}

describe("MainLayout scroll restoration", () => {
  afterEach(() => {
    vi.doUnmock("react");
    vi.doUnmock("react-router-dom");
    vi.doUnmock("./Sidebar");
    vi.doUnmock("@terminal/components/ui/tooltip");
    vi.doUnmock("@terminal/pages/TerminalPage");
    vi.doUnmock("@terminal/pages/FileTransferWorkspace");
    vi.resetModules();
  });

  it("resets the reused page scroll container to the top on route changes", async () => {
    const scrollContainer = { scrollTop: 320 };
    const { MainLayout } = await importMainLayoutForRoute(
      "/connections",
      { current: scrollContainer },
      { current: { scrollTop: 0 } }
    );

    MainLayout();

    expect(scrollContainer.scrollTop).toBe(0);
  });

  it("keeps the terminal route from touching the hidden page scroll container", async () => {
    const scrollContainer = { scrollTop: 320 };
    const { MainLayout } = await importMainLayoutForRoute(
      "/terminal",
      { current: scrollContainer },
      { current: { scrollTop: 0 } }
    );

    const layout = MainLayout() as AnyPropsElement;
    const shell = layout.props.children as AnyPropsElement;
    const sheet = Children.toArray(shell.props.children)[1] as AnyPropsElement;
    const { terminalMain } = getPersistentWorkspaceMains(layout);

    expect(scrollContainer.scrollTop).toBe(320);
    expect(sheet.props.className?.split(" ")).toContain("cs-sheet");
    expect(terminalMain.props.className?.split(" ")).toEqual(
      expect.arrayContaining(["min-h-0", "flex-1", "overflow-hidden"])
    );
  });

  it("进入文件传输连接详情时重置文件传输工作区的滚动位置", async () => {
    const mainScrollContainer = { scrollTop: 320 };
    const fileTransferContainer = { scrollTop: 320 };
    const fileTransferScrollRef = { current: fileTransferContainer };
    const { MainLayout } = await importMainLayoutForRoute(
      "/file-transfer/conn-1",
      { current: mainScrollContainer },
      fileTransferScrollRef
    );

    const { terminalMain, workspaceMain } = getPersistentWorkspaceMains(
      MainLayout() as AnyPropsElement
    );

    expect(fileTransferContainer.scrollTop).toBe(0);
    expect(mainScrollContainer.scrollTop).toBe(320);
    expect(getElementRef(terminalMain)).toBeNull();
    expect(getElementRef(workspaceMain)).toBe(fileTransferScrollRef);
  });

  it("uses the standard scrollable page container for the file-transfer workspace", async () => {
    const { MainLayout } = await importMainLayoutForRoute(
      "/file-transfer",
      { current: { scrollTop: 0 } },
      { current: { scrollTop: 0 } }
    );

    const { workspaceMain } = getPersistentWorkspaceMains(
      MainLayout() as AnyPropsElement
    );
    const className = workspaceMain.props.className as string;

    expect(className).toContain("overflow-auto");
    expect(className).toContain("bg-muted/30");
    expect(className).toContain("p-6");
  });

  it("进入任意文件传输连接详情时重置工作区滚动位置", async () => {
    const { shouldResetFileTransferScroll } = await importMainLayoutForRoute(
      "/file-transfer",
      { current: { scrollTop: 0 } },
      { current: { scrollTop: 0 } }
    );

    expect(shouldResetFileTransferScroll("/file-transfer/conn-1")).toBe(true);
    expect(shouldResetFileTransferScroll("/file-transfer/conn-2")).toBe(true);
    expect(shouldResetFileTransferScroll("/file-transfer")).toBe(false);
  });
});
