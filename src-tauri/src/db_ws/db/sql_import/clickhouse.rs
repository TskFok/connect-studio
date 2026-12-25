//! ClickHouse 的 SQL 脚本导入。

use super::runner::{run_import_statements, ChannelStatementSource, ImportExecutor};
use super::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::clickhouse;
use std::time::Instant;

impl ImportExecutor for clickhouse_rs::Client {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        clickhouse::run_sql_on_client(self, stmt, false, Instant::now())
            .await
            .map(|_| ())
    }
}

/// ClickHouse 没有可回滚的事务，拒绝而不是退化成逐条提交。
pub fn reject_transactional(transactional: bool) -> Result<(), String> {
    if transactional {
        return Err(
            "ClickHouse 不支持整体事务回滚，请取消勾选「失败或中断时整体回滚」后重试。".to_string(),
        );
    }
    Ok(())
}

pub async fn import(
    client: &clickhouse_rs::Client,
    request: SqlImportRequest,
) -> Result<TxRunOutcome, String> {
    let SqlImportRequest {
        database,
        script,
        transactional,
        gate,
        record,
        on_eof,
    } = request;
    reject_transactional(transactional)?;
    let token = &gate.token;
    let mut client = match database
        .as_deref()
        .map(str::trim)
        .filter(|db| !db.is_empty())
    {
        Some(db) => client.clone().with_database(db.to_string()),
        None => client.clone(),
    };
    let mut source = ChannelStatementSource::spawn(script, token.clone());
    let result = run_import_statements(&mut source, token, &mut client, record, on_eof)
        .await
        .map(|()| TxRunOutcome::NonTransactional);
    drop(source);
    result
}
