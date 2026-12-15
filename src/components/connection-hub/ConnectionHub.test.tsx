// @vitest-environment jsdom
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  ConnectionActiveStrip,
  ConnectionGroupSection,
  ConnectionHubHeader,
  useConnectionViewMode,
} from "./ConnectionHub";

function ViewModeHarness({ storageKey }: { storageKey: string }) {
  const [viewMode, setViewMode] = useConnectionViewMode(storageKey);
  return (
    <ConnectionHubHeader
      emblem="SSH"
      emblemTone="ssh"
      title="测试连接管理"
      subtitle="共 2 个连接"
      searchValue=""
      onSearchChange={vi.fn()}
      filters={[
        { id: "all", label: "全部", count: 2 },
        { id: "active", label: "已连接", count: 1 },
      ]}
      activeFilter="all"
      onFilterChange={vi.fn()}
      viewMode={viewMode}
      onViewModeChange={setViewMode}
    />
  );
}

describe("ConnectionHub V1 primitives", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("支持卡片/列表视图切换并持久化到 localStorage", () => {
    render(<ViewModeHarness storageKey="cs.test.view" />);

    const cardsBtn = screen.getByRole("button", { name: "卡片" });
    const listBtn = screen.getByRole("button", { name: "列表" });

    expect(cardsBtn).toHaveAttribute("aria-pressed", "true");
    expect(listBtn).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(listBtn);

    expect(listBtn).toHaveAttribute("aria-pressed", "true");
    expect(window.localStorage.getItem("cs.test.view")).toBe("list");
  });

  it("支持分组折叠与活跃会话直达条点击", () => {
    const onToggle = vi.fn();
    const onJump = vi.fn();

    render(
      <>
        <ConnectionActiveStrip
          label="活跃会话直达"
          items={[
            {
              id: "conn-1",
              name: "prod-gateway",
              subtitle: "10.0.0.1:22",
              onClick: onJump,
            },
          ]}
        />
        <ConnectionGroupSection
          title="生产环境"
          count={1}
          collapsed={false}
          onToggle={onToggle}
        >
          <div>组内连接内容</div>
        </ConnectionGroupSection>
      </>,
    );

    fireEvent.click(screen.getByRole("button", { name: /prod-gateway/ }));
    expect(onJump).toHaveBeenCalledOnce();

    expect(screen.getByText("组内连接内容")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /生产环境/ }));
    expect(onToggle).toHaveBeenCalledOnce();
  });
});
