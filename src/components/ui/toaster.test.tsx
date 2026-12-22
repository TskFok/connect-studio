import { act, cleanup, render, screen } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach, describe, expect, it } from "vitest";
import { Toaster } from "./toaster";

describe("Toaster", () => {
  afterEach(() => {
    act(() => void toast.dismiss());
    cleanup();
  });

  it("带 id 的容器只显示发给自己的提示，其余提示归默认容器", async () => {
    render(
      <>
        <div data-testid="default">
          <Toaster theme="light" />
        </div>
        <div data-testid="db">
          <Toaster id="db" theme="light" />
        </div>
      </>
    );
    act(() => {
      toast.success("默认提示");
      toast.error("数据库提示", { toasterId: "db" });
    });

    const inDefault = await screen.findByText("默认提示");
    const inDb = await screen.findByText("数据库提示");
    expect(screen.getByTestId("default")).toContainElement(inDefault);
    expect(screen.getByTestId("default")).not.toContainElement(inDb);
    expect(screen.getByTestId("db")).toContainElement(inDb);
  });
});
