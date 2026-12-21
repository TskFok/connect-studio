import type { ForeignKeyInfo } from "../../types";

type ForeignKeyDiagramProps = {
  fks: ForeignKeyInfo[];
};

/**
 * 外键关系图：每条外键一行「子表 —约束→ 父表」。
 * 与 buildForeignKeyMermaidDiagram 生成的 Mermaid 源码表达同一结构，
 * 但直接用 DOM + CSS 渲染，随主题变量切换配色，无需加载图表库。
 */
export function ForeignKeyDiagram({ fks }: ForeignKeyDiagramProps) {
  if (!fks.length) {
    return (
      <div className="fk-diagram fk-diagram--empty" data-testid="fk-diagram">
        无外键关联
      </div>
    );
  }

  return (
    <ul className="fk-diagram" data-testid="fk-diagram" aria-label="外键关系图">
      {fks.map((fk, index) => {
        const child = `${fk.table_schema}.${fk.table_name}`;
        const parent = `${fk.referenced_table_schema}.${fk.referenced_table_name}`;
        const cols = fk.column_names.join(", ");
        const rcols = fk.referenced_column_names.join(", ");
        return (
          <li
            key={`${fk.direction}:${fk.constraint_name}:${index}`}
            className="fk-diagram__row"
          >
            <span className="fk-diagram__node" title={child}>
              {child}
            </span>
            <span className="fk-diagram__edge">
              <span className="fk-diagram__label">
                <span className="fk-diagram__constraint">{fk.constraint_name}</span>
                {`: ${cols} → ${rcols}`}
                <span className="fk-diagram__direction">{fk.direction}</span>
              </span>
              <span className="fk-diagram__arrow" aria-hidden="true" />
            </span>
            <span className="fk-diagram__node" title={parent}>
              {parent}
            </span>
          </li>
        );
      })}
    </ul>
  );
}
