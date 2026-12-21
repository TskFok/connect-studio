import type { DatabaseType } from "../../../types";
import type {
  TableSortField as SortField,
} from "../../../stores/tableDataStore";

/** 构建当前数据查询的完整 SQL（用于展示，反映实际执行的查询）。 */
export function buildCurrentDataSql({
  executedSql,
  database,
  table,
  currentDatabaseType,
  selectColumns,
  whereClause,
  sortFields,
  page,
  pageSize,
}: {
  executedSql: string | null;
  database: string;
  table: string;
  currentDatabaseType: DatabaseType;
  selectColumns: string[] | undefined;
  whereClause: string;
  sortFields: SortField[];
  page: number;
  pageSize: number;
}): string {
  return (
    executedSql ||
    (database && table
      ? (() => {
          const quoteIdentifier = (value: string) =>
            currentDatabaseType === "postgres"
              ? `"${String(value).replace(/"/g, '""')}"`
              : currentDatabaseType === "sqlserver"
                ? `[${String(value).replace(/]/g, "]]")}]`
                : `\`${String(value).replace(/`/g, "``")}\``;
          const selectPart =
            selectColumns && selectColumns.length > 0
              ? selectColumns.map((c) => quoteIdentifier(c)).join(", ")
              : "*";
          const wherePart = whereClause.trim() ? ` WHERE ${whereClause}` : "";
          const orderPart =
            sortFields.length > 0
              ? ` ORDER BY ${sortFields
                  .map((f) => `${quoteIdentifier(String(f.column))} ${f.order}`)
                  .join(", ")}`
              : "";
          const offset = (page - 1) * pageSize;
          if (currentDatabaseType === "sqlserver") {
            const sqlServerOrderPart = orderPart || " ORDER BY (SELECT 0)";
            return `SELECT ${selectPart} FROM ${quoteIdentifier(database)}.${quoteIdentifier(table)}${wherePart}${sqlServerOrderPart} OFFSET ${offset} ROWS FETCH NEXT ${pageSize} ROWS ONLY`;
          }
          return `SELECT ${selectPart} FROM ${quoteIdentifier(database)}.${quoteIdentifier(table)}${wherePart}${orderPart} LIMIT ${pageSize} OFFSET ${offset}`;
        })()
      : "")
  );
}
