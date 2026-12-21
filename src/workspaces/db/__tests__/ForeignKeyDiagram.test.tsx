import { describe, it, expect } from "vitest";
import { render, screen, within } from "@testing-library/react";
import { ForeignKeyDiagram } from "../components/foreignKey/ForeignKeyDiagram";
import type { ForeignKeyInfo } from "../types";

const baseFk: ForeignKeyInfo = {
  constraint_name: "fk_u",
  direction: "outgoing",
  table_schema: "db",
  table_name: "orders",
  column_names: ["user_id", "tenant_id"],
  referenced_table_schema: "db",
  referenced_table_name: "users",
  referenced_column_names: ["id", "tenant_id"],
  update_rule: "CASCADE",
  delete_rule: "RESTRICT",
};

describe("ForeignKeyDiagram", () => {
  it("无外键时显示占位", () => {
    render(<ForeignKeyDiagram fks={[]} />);
    expect(screen.getByTestId("fk-diagram")).toHaveTextContent("无外键关联");
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);
  });

  it("每条外键渲染为子表 → 父表一行，并标注约束、列与方向", () => {
    render(
      <ForeignKeyDiagram
        fks={[
          baseFk,
          {
            ...baseFk,
            constraint_name: "fk_item_order",
            direction: "incoming",
            table_name: "order_items",
            column_names: ["order_id"],
            referenced_table_name: "orders",
            referenced_column_names: ["id"],
          },
        ]}
      />
    );

    const rows = screen.getAllByRole("listitem");
    expect(rows).toHaveLength(2);

    const first = within(rows[0]);
    const nodes = rows[0].querySelectorAll(".fk-diagram__node");
    expect([...nodes].map((n) => n.textContent)).toEqual(["db.orders", "db.users"]);
    expect(first.getByText("fk_u")).toBeInTheDocument();
    expect(rows[0]).toHaveTextContent("user_id, tenant_id → id, tenant_id");
    expect(first.getByText("outgoing")).toBeInTheDocument();

    const secondNodes = rows[1].querySelectorAll(".fk-diagram__node");
    expect([...secondNodes].map((n) => n.textContent)).toEqual([
      "db.order_items",
      "db.orders",
    ]);
    expect(within(rows[1]).getByText("incoming")).toBeInTheDocument();
  });

  it("表名与列名按文本渲染，不解析 HTML", () => {
    const { container } = render(
      <ForeignKeyDiagram
        fks={[{ ...baseFk, table_name: "<img src=x onerror=alert(1)>" }]}
      />
    );
    expect(container.querySelector("img, [onerror]")).toBeNull();
    expect(screen.getByText("db.<img src=x onerror=alert(1)>")).toBeInTheDocument();
  });
});
