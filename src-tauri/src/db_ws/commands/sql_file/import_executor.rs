//! 按数据库类型执行导入语句的执行器（含事务控制）。

use crate::db_ws::db::clickhouse;
use crate::db_ws::db::postgres_ddl::format_pg_error;
use crate::db_ws::db::sqlserver;
use std::time::Instant;

use super::*;

pub(super) trait ImportExecutor {
    fn run_statement(
        &mut self,
        stmt: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

pub(super) trait TransactionalImportExecutor: ImportExecutor {
    fn begin_transaction(&mut self)
        -> impl std::future::Future<Output = Result<(), String>> + Send;
    fn commit_transaction(
        &mut self,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
    fn rollback_transaction(
        &mut self,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

impl ImportExecutor for mysql_async::Conn {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        if is_select_like(stmt) {
            let _: Vec<mysql_async::Row> = self.query(stmt).await.map_err(|e| format!("{}", e))?;
        } else {
            self.query_drop(stmt).await.map_err(|e| format!("{}", e))?;
        }
        Ok(())
    }
}

impl TransactionalImportExecutor for mysql_async::Conn {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.query_drop("SET autocommit = 0")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))?;
        self.query_drop("START TRANSACTION")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.query_drop("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {e}"))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.query_drop("ROLLBACK")
            .await
            .map_err(|e| format!("回滚事务失败: {e}"))
    }
}

impl ImportExecutor for deadpool_postgres::Client {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.simple_query(stmt)
            .await
            .map(|_| ())
            .map_err(|e| format_pg_error("导入 SQL", e))
    }
}

impl TransactionalImportExecutor for deadpool_postgres::Client {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("BEGIN")
            .await
            .map_err(|e| format!("开启事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("ROLLBACK")
            .await
            .map_err(|e| format!("回滚事务失败: {}", format_pg_error("导入 SQL", e)))
    }
}

impl ImportExecutor for sqlserver::SqlServerConnection {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.simple_query(stmt)
            .await
            .map_err(|e| sqlserver::normalize_sqlserver_error("导入 SQL", e.to_string()))?
            .into_results()
            .await
            .map(|_| ())
            .map_err(|e| sqlserver::normalize_sqlserver_error("导入 SQL", e.to_string()))
    }
}

impl TransactionalImportExecutor for sqlserver::SqlServerConnection {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.run_statement("BEGIN TRANSACTION")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.run_statement("COMMIT TRANSACTION")
            .await
            .map_err(|e| format!("提交事务失败: {e}"))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.run_statement("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION")
            .await
            .map_err(|e| format!("回滚事务失败: {e}"))
    }
}

impl ImportExecutor for clickhouse_rs::Client {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        clickhouse::run_sql_on_client(self, stmt, false, Instant::now())
            .await
            .map(|_| ())
    }
}
