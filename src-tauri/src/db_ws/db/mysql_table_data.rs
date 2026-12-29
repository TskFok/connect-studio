//! MySQL 表数据的计数、分页与完整行读取。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_deferred_fields::{self, MysqlColumn, Projection};
use crate::db_ws::db::mysql_rows::{binary_key_param, bit_param, json_to_mysql_value};
use crate::db_ws::db::mysql_value::{
    float_key_param, mysql_binary_key_to_json, mysql_result_row_to_json,
};
use crate::db_ws::db::result_budget::ResultBudget;
use crate::db_ws::db::sql_utils::{esc_id, mysql_count_query, validate_where_clause};
use crate::db_ws::db::table_pagination::{
    load_table_metadata, ColumnMetadata, Engine, IntegerKind, IntegerValue, PagePlan, TableMetadata,
};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::models::types::{QueryResult, TablePageResult};
use mysql_async::prelude::*;
use mysql_async::{Pool, Value as MyValue};
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::time::Instant;

/// 一次集合查询同时获取真实主键、整数类型和空页列名；不信任视图传播的 COLUMN_KEY。
pub(crate) async fn fetch_table_page_metadata(
    conn: &mut mysql_async::Conn,
    database: &str,
    table: &str,
) -> Result<TableMetadata, String> {
    let rows: Vec<mysql_async::Row> = conn.exec(
        "SELECT c.COLUMN_NAME AS column_name, c.DATA_TYPE AS data_type, c.COLUMN_TYPE AS column_type, \
         k.ORDINAL_POSITION AS primary_position, t.TABLE_TYPE AS table_type, c.EXTRA AS extra \
         FROM INFORMATION_SCHEMA.COLUMNS c \
         JOIN INFORMATION_SCHEMA.TABLES t ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME \
         LEFT JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE k ON k.TABLE_SCHEMA = c.TABLE_SCHEMA \
          AND k.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME AND k.CONSTRAINT_NAME = 'PRIMARY' \
         WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ? ORDER BY c.ORDINAL_POSITION",
        (database, table),
    ).await.map_err(|e| format!("查询表分页元数据失败: {}", e))?;
    let trusted = rows
        .first()
        .and_then(|r| r.get::<String, _>("table_type"))
        .is_some_and(|t| t == "BASE TABLE");
    let columns = rows
        .iter()
        .map(|row| {
            let data_type: String = row.get("data_type").unwrap_or_default();
            let column_type: String = row.get("column_type").unwrap_or_default();
            let primary_position: Option<u64> = row.get("primary_position").unwrap_or(None);
            ColumnMetadata {
                name: row.get("column_name").unwrap_or_default(),
                primary_position: primary_position.and_then(|p| i32::try_from(p).ok()),
                integer_kind: if matches!(
                    data_type.as_str(),
                    "tinyint" | "smallint" | "mediumint" | "int" | "bigint"
                ) {
                    Some(if column_type.to_ascii_lowercase().contains("unsigned") {
                        IntegerKind::Unsigned
                    } else {
                        IntegerKind::Signed
                    })
                } else {
                    None
                },
            }
        })
        .collect();
    let mut metadata = TableMetadata::new(columns, trusted);
    metadata.mysql_columns = rows
        .iter()
        .map(|row| MysqlColumn {
            name: row.get("column_name").unwrap_or_default(),
            data_type: row
                .get::<String, _>("data_type")
                .unwrap_or_default()
                .to_ascii_lowercase(),
            column_type: row
                .get::<String, _>("column_type")
                .unwrap_or_default()
                .to_ascii_lowercase(),
            unsigned: row
                .get::<String, _>("column_type")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains("unsigned"),
            invisible: row
                .get::<String, _>("extra")
                .unwrap_or_default()
                .split_whitespace()
                .any(|word| word.eq_ignore_ascii_case("INVISIBLE")),
        })
        .collect();
    if !trusted {
        return Ok(metadata);
    }
    // SHOW INDEX 只需任一列的某种权限，能完整证明 PRIMARY 的列数；COLUMNS/KCU
    // 可能只显示当前账号可见的列。读取失败时保守回退 OFFSET，不影响普通浏览。
    let indexes: Vec<mysql_async::Row> = conn
        .query(format!(
            "SHOW INDEX FROM {}.{} WHERE Key_name = 'PRIMARY'",
            esc_id(database),
            esc_id(table),
        ))
        .await
        .unwrap_or_default();
    let complete_primary_keys: Vec<String> = indexes
        .iter()
        .map(|row| {
            row.get::<Option<String>, _>("Column_name")
                .flatten()
                .unwrap_or_default()
        })
        .collect();
    Ok(metadata.with_primary_key_evidence(&complete_primary_keys))
}

/// 主键定位值对应的参数。
fn key_param(metadata: &TableMetadata, key: &str, value: &JsonValue) -> MyValue {
    let is = |matches: fn(&MysqlColumn) -> bool| {
        metadata
            .mysql_columns
            .iter()
            .any(|column| column.name == key && matches(column))
    };
    let converted = if is(MysqlColumn::is_bit) {
        bit_param(value)
    } else if is(MysqlColumn::is_float) {
        float_key_param(value)
    } else if is_binary_key(metadata, key) {
        binary_key_param(value)
    } else {
        None
    };
    json_to_mysql_value(converted.as_ref().unwrap_or(value))
}

fn is_binary_key(metadata: &TableMetadata, name: &str) -> bool {
    metadata.primary_keys.iter().any(|key| key == name)
        && metadata
            .mysql_columns
            .iter()
            .any(|column| column.name == name && column.is_binary())
}

/// 表数据的行；二进制主键写成可以原样用于定位的形式。
/// 完整行以二进制协议读取，数值须与表格的写法相同，前端才能用主键对应到原来的行。
fn table_row_to_json(row: &mysql_async::Row, binary_keys: &[usize]) -> Vec<JsonValue> {
    let mut values = mysql_result_row_to_json(row);
    for &index in binary_keys {
        if let Some(value) = row.as_ref(index) {
            values[index] = mysql_binary_key_to_json(value);
        }
    }
    values
}

fn binary_key_indexes(metadata: &TableMetadata, columns: &[String]) -> Vec<usize> {
    (0..columns.len())
        .filter(|&index| is_binary_key(metadata, &columns[index]))
        .collect()
}

/// 查询拥有连接直到取消清理完成，旧取消不能命中连接池中的下一条查询。
pub(crate) async fn finish_mysql_table_query<T>(
    conn: mysql_async::Conn,
    result: Result<T, String>,
    cancellation: &TableQueryCancellation,
) -> Result<T, String> {
    if result.is_err() {
        if cancellation.is_cancelled() {
            let thread_id = conn.id();
            let opts = conn.opts().clone();
            // 使用独立连接，避免原池已耗尽时取消也在等待连接。
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let mut killer = mysql_async::Conn::new(opts).await?;
                // 原连接将被丢弃，终止会话也能覆盖 COM_QUERY 尚未开始的竞态。
                let killed = killer
                    .query_drop(format!("KILL CONNECTION {}", thread_id))
                    .await;
                let _ = killer.disconnect().await;
                killed
            })
            .await;
        }
        // 不归还含未读结果的连接，也不为清理而排空昂贵的结果集。
        conn.disconnect_immediately();
    }
    result
}

pub async fn query_table_count(
    pool: &Pool,
    database: &str,
    table: &str,
    where_clause: Option<String>,
    cancellation: &TableQueryCancellation,
) -> Result<u64, String> {
    let where_sql = match &where_clause {
        Some(w) if !w.trim().is_empty() => {
            validate_where_clause(w)?;
            format!(" WHERE {}", w)
        }
        _ => String::new(),
    };

    let count_sql = mysql_count_query(database, table, &where_sql);

    let mut conn = cancellation.run(get_conn_with_retry(pool)).await?;
    let result = cancellation
        .run(async {
            Ok(conn
                .query_first(&count_sql)
                .await
                .map_err(|e| format!("查询总数失败: {}", e))?
                .unwrap_or(0))
        })
        .await;
    finish_mysql_table_query(conn, result, cancellation).await
}

pub async fn query_table_data(
    pool: &Pool,
    request: &TableDataRequest,
    cancellation: &TableQueryCancellation,
) -> Result<TablePageResult, String> {
    let start = Instant::now();

    // 构建 WHERE 子句（校验以防御 SQL 注入）
    let where_sql = match &request.where_clause {
        Some(w) if !w.trim().is_empty() => {
            validate_where_clause(w)?;
            format!(" WHERE ({})", w)
        }
        _ => String::new(),
    };

    let mut conn = cancellation.run(get_conn_with_retry(pool)).await?;
    let result = cancellation
        .run(async {
            let context = request.page_context(Engine::MySql);
            let metadata = load_table_metadata(&context, &mut conn, |conn, context| {
                Box::pin(fetch_table_page_metadata(
                    conn,
                    &context.database,
                    &context.table,
                ))
            })
            .await?;

            // 1) 查询总数（skip_count 为 true 时跳过，用于大数据量表加快首屏显示）
            let total: u64 = if request.skip_count == Some(true) {
                0
            } else {
                let count_sql = mysql_count_query(&request.database, &request.table, &where_sql);
                conn.query_first(&count_sql)
                    .await
                    .map_err(|e| format!("查询总数失败: {}", e))?
                    .unwrap_or(0)
            };

            // 保留自动补主键的既有行为：前端隐藏列仍可用于编辑和行选择。
            let selected_columns = metadata.selected_columns(&request.select_columns);
            let projection = Projection::new(
                &metadata.mysql_columns,
                &metadata.primary_keys,
                metadata.reliable_primary_keys,
                selected_columns.as_deref(),
            );
            let select_part = &projection.sql;
            // 必须限定原表列，避免同名 SELECT 预览别名改变排序。
            let fallback_order = mysql_deferred_fields::order_by(
                &request.stable_sort_pairs(&metadata.primary_keys),
                &request.table,
            );
            let plan = PagePlan::new(
                context,
                metadata.clone(),
                request.page,
                request.navigation.as_ref(),
            );
            let qualified_table =
                format!("{}.{}", esc_id(&request.database), esc_id(&request.table));
            let quoted_key = plan.key_column.as_deref().map(esc_id).unwrap_or_default();
            let data_sql = plan.sql(select_part, &qualified_table, &quoted_key, &fallback_order);
            // 保留文本协议，避免切换 prepared/binary 后日期微秒、午夜时间等展示发生变化。
            // 边界来自真实整数主键的 i64/u64 解析后规范十进制，客户端文本不会进入 SQL。
            let mut stream = conn
                .query_iter(&data_sql)
                .await
                .map_err(|e| format!("查询数据失败: {}", e))?;
            let raw_columns: Vec<String> = stream
                .columns_ref()
                .iter()
                .map(|column| column.name_str().to_string())
                .collect();
            let mut columns = raw_columns.clone();
            let finish_row = projection.prepare_rows(&mut columns);
            if columns.is_empty() {
                columns = projection.columns.clone();
            }
            let key_index = plan
                .key_column
                .as_ref()
                .and_then(|key| raw_columns.iter().position(|column| column == key));
            let binary_keys = binary_key_indexes(&metadata, &raw_columns);
            let mut budget = ResultBudget::default();
            budget.add_columns(&columns)?;
            let mut json_rows = Vec::new();
            let (mut first, mut last) = (None, None);
            while let Some(row) = stream
                .next()
                .await
                .map_err(|e| format!("查询数据失败: {}", e))?
            {
                // 先从原始整数读取游标，避免经过 JSON 数字造成精度损失。
                let boundary = key_index
                    .and_then(|i| row.as_ref(i))
                    .and_then(|value| IntegerValue::from_mysql(value, plan.integer_kind()?));
                if json_rows.is_empty() {
                    first = boundary;
                }
                last = boundary;
                let mut values = table_row_to_json(&row, &binary_keys);
                finish_row(&mut values);
                // 按实际返回的预览标记计数，辅助长度列不计入结果预算。
                budget.add_row(&values)?;
                json_rows.push(values);
            }
            if plan.reverse {
                json_rows.reverse();
                std::mem::swap(&mut first, &mut last);
            }
            let pagination = plan.pagination(first, last, json_rows.len());
            Ok(TablePageResult {
                result: QueryResult {
                    columns,
                    rows: json_rows,
                    total,
                    execution_time_ms: start.elapsed().as_millis() as u64,
                },
                pagination,
                executed_sql: Some(data_sql),
            })
        })
        .await;
    finish_mysql_table_query(conn, result, cancellation).await
}

/// 按完整主键批量读取完整值；指定列时自动补齐主键，不经过分页预览。
pub async fn query_full_rows(pool: &Pool, request: FullRowsRequest) -> Result<QueryResult, String> {
    let start = Instant::now();
    let mut conn = get_conn_with_retry(pool).await?;
    let metadata = fetch_table_page_metadata(&mut conn, &request.database, &request.table).await?;
    let locators = request.primary_keys.unwrap_or_else(|| {
        request
            .primary_key_values
            .into_iter()
            .map(|value| HashMap::from([(request.primary_key_column.clone(), value)]))
            .collect()
    });
    let (sql, values) = mysql_deferred_fields::full_rows_query(
        &request.database,
        &request.table,
        &metadata.mysql_columns,
        &metadata.primary_keys,
        metadata.reliable_primary_keys,
        &locators,
        request.select_columns.as_deref(),
    )?;
    // 参数按行依次排列，每行的顺序与主键列一致。
    let params: Vec<MyValue> = values
        .iter()
        .zip(metadata.primary_keys.iter().cycle())
        .map(|(value, key)| key_param(&metadata, key, value))
        .collect();

    let result = async {
        let mut stream = conn
            .exec_iter(&sql, mysql_async::Params::Positional(params))
            .await
            .map_err(|e| format!("查询完整行数据失败: {}", e))?;
        let columns: Vec<String> = stream
            .columns_ref()
            .iter()
            .map(|column| column.name_str().to_string())
            .collect();
        let binary_keys = binary_key_indexes(&metadata, &columns);
        let mut budget = ResultBudget::default();
        budget.add_columns(&columns)?;
        let mut rows = Vec::new();
        while let Some(row) = stream
            .next()
            .await
            .map_err(|e| format!("查询完整行数据失败: {}", e))?
        {
            let values = table_row_to_json(&row, &binary_keys);
            budget.add_row(&values)?;
            rows.push(values);
        }
        Ok(QueryResult {
            total: rows.len() as u64,
            columns,
            rows,
            execution_time_ms: start.elapsed().as_millis() as u64,
        })
    }
    .await;
    if result.is_err() {
        conn.disconnect_immediately();
    }
    result
}
