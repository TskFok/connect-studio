use crate::db_ws::db::clickhouse::ClickHousePoolHandle;
use crate::db_ws::db::connection::DatabasePoolHandle;
use crate::db_ws::db::sql_utils::{validate_column_extra, validate_column_type};
use crate::db_ws::db::sqlserver::SqlServerPool;
use crate::db_ws::db::{clickhouse_ddl, mysql_ddl, postgres_ddl, sqlite, sqlserver_ddl};
use crate::db_ws::models::types::{
    AddColumnRequest, AlterColumnRequest, CreateTableRequest, DatabaseType,
};
use deadpool_postgres::Pool as PgPool;
use deadpool_sqlite::Pool as SqlitePool;
use futures_util::future::{ready, BoxFuture};
use mysql_async::Pool;

pub type DdlFuture<'a, T = ()> = BoxFuture<'a, Result<T, String>>;

/// 建库/改库时指定的字符集与排序规则。只有 MySQL 使用，其他引擎忽略或拒绝。
#[derive(Clone, Copy)]
pub struct DatabaseCharset<'a> {
    pub character_set: &'a str,
    pub collation: &'a str,
}

/// 各数据库引擎的统一入口，目前覆盖库、表和列的增删改及其 SQL 预览。
///
/// 「库」在 PostgreSQL / SQL Server 下指 schema。所有引擎相关的方法都没有默认实现：
/// 不支持的操作必须由该引擎明确返回错误，新增引擎时遗漏会直接编译失败。
pub trait DatabaseAdapter: Send + Sync {
    fn database_type(&self) -> DatabaseType;

    fn create_database<'a>(&'a self, name: &'a str, charset: DatabaseCharset<'a>) -> DdlFuture<'a>;

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a>;

    /// 重命名不是原子操作的引擎，每提交一步就用受影响的库名调用 `on_committed`，
    /// 使调用方在后续步骤失败时也能清理已过期的元数据。
    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        charset: DatabaseCharset<'a>,
        on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a>;

    fn alter_database_charset<'a>(
        &'a self,
        database: &'a str,
        charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a>;

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a>;

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a>;

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a>;

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a>;

    fn alter_table_engine<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        engine: &'a str,
    ) -> DdlFuture<'a>;

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a>;

    /// 修改列不是原子操作的引擎，在列定义提交后、执行后续语句前调用 `on_committed`，
    /// 使调用方在后续语句失败时也能清理已过期的元数据。
    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a>;

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a>;

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String>;

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String>;

    fn alter_table_engine_sql(
        &self,
        database: &str,
        table: &str,
        engine: &str,
    ) -> Result<String, String>;

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String>;

    /// 修改列的预览依赖当前列定义或主键，可能需要读取数据库元数据，但不执行 DDL。
    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>>;

    /// 表属性预览：先重命名，再对新表名修改引擎。
    fn table_properties_sqls(
        &self,
        database: &str,
        table: &str,
        new_name: &str,
        engine: Option<&str>,
    ) -> Result<Vec<String>, String> {
        if new_name.trim().is_empty() {
            return Err("表名不能为空".to_string());
        }
        let mut sqls = Vec::new();
        if table != new_name {
            sqls.push(self.rename_table_sql(database, table, new_name)?);
        }
        if let Some(engine) = engine {
            sqls.push(self.alter_table_engine_sql(database, new_name, engine)?);
        }
        Ok(sqls)
    }
}

const POSTGRES_CHARSET_UNSUPPORTED: &str =
    "PostgreSQL schema 不支持修改字符集/排序规则，请通过数据库（cluster）级别配置";
const POSTGRES_ENGINE_UNSUPPORTED: &str = "PostgreSQL 不支持修改存储引擎";
const SQLSERVER_CHARSET_UNSUPPORTED: &str = "SQL Server 暂不支持修改数据库字符集/排序规则";
const CLICKHOUSE_CHARSET_UNSUPPORTED: &str = "ClickHouse 不支持修改数据库字符集/排序规则";
const CLICKHOUSE_ENGINE_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改表引擎，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED: &str =
    "PostgreSQL 不支持调整列顺序，请通过新增列后逐列迁移数据来实现";
const SQLITE_ALTER_COLUMN_UNSUPPORTED: &str =
    "SQLite 暂不支持修改列定义，请通过新建表迁移数据完成该操作";
const CLICKHOUSE_ADD_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板新增列，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改列定义或列顺序，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_DROP_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板删除列，请使用 SQL 编辑器执行明确的 ALTER TABLE";

fn unsupported<'a, T: Send + 'a>(message: impl Into<String>) -> DdlFuture<'a, T> {
    Box::pin(ready(Err(message.into())))
}

fn validate_column(column_type: &str, extra: &str) -> Result<(), String> {
    validate_column_type(column_type)?;
    validate_column_extra(extra)
}

fn validate_postgres_alter_column(request: &AlterColumnRequest) -> Result<(), String> {
    validate_column(&request.column_type, &request.extra)?;
    // PostgreSQL 不支持像 MySQL 那样的 FIRST/AFTER 列重排。
    if request.column_placement.is_some() {
        return Err(POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED.to_string());
    }
    Ok(())
}

pub struct MySqlDatabaseAdapter {
    pool: Pool,
}

pub struct PostgresDatabaseAdapter {
    pool: PgPool,
}

pub struct SqliteDatabaseAdapter {
    pool: SqlitePool,
}

pub struct SqlServerDatabaseAdapter {
    pool: SqlServerPool,
}

pub struct ClickHouseDatabaseAdapter {
    handle: ClickHousePoolHandle,
}

impl MySqlDatabaseAdapter {
    pub fn new(pool: Pool) -> Self {
        Self { pool }
    }

    pub fn pool_clone(&self) -> Pool {
        self.pool.clone()
    }

    pub fn into_pool(self) -> Pool {
        self.pool
    }
}

impl DatabaseAdapter for MySqlDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::MySql
    }

    fn create_database<'a>(&'a self, name: &'a str, charset: DatabaseCharset<'a>) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::create_database(
            &self.pool,
            name,
            charset.character_set,
            charset.collation,
        ))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_database(&self.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        charset: DatabaseCharset<'a>,
        on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::rename_database(
            &self.pool,
            old_name,
            new_name,
            charset.character_set,
            charset.collation,
            on_committed,
        ))
    }

    fn alter_database_charset<'a>(
        &'a self,
        database: &'a str,
        charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::alter_database_charset(
            &self.pool,
            database,
            charset.character_set,
            charset.collation,
        ))
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        engine: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::alter_table_engine(
            &self.pool, database, table, engine,
        ))
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::add_column(&self.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::alter_column(&self.pool, database, table, request, on_committed).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_column(&self.pool, database, table, column))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![mysql_ddl::build_create_table_sql(database, request)?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(mysql_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        database: &str,
        table: &str,
        engine: &str,
    ) -> Result<String, String> {
        mysql_ddl::build_alter_table_engine_sql(database, table, engine)
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column(&request.column_type, &request.extra)?;
        Ok(vec![mysql_ddl::build_add_column_sql(
            database, table, request,
        )])
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::preview_alter_column(&self.pool, database, table, request).await
        })
    }
}

impl PostgresDatabaseAdapter {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool_clone(&self) -> PgPool {
        self.pool.clone()
    }

    pub fn close(&self) {
        self.pool.close();
    }
}

impl DatabaseAdapter for PostgresDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::Postgres
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::create_schema(&self.pool, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_schema(&self.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::rename_schema(&self.pool, old_name, new_name))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(POSTGRES_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(POSTGRES_ENGINE_UNSUPPORTED)
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        // PostgreSQL 总是在末尾添加列，`after_column` 不生效。
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            postgres_ddl::add_column(&self.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_postgres_alter_column(request)?;
            postgres_ddl::alter_column(&self.pool, database, table, request).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_column(
            &self.pool, database, table, column,
        ))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        let (create, after) = postgres_ddl::build_create_table_sqls(database, request)?;
        Ok(std::iter::once(create).chain(after).collect())
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(postgres_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(POSTGRES_ENGINE_UNSUPPORTED.to_string())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column(&request.column_type, &request.extra)?;
        Ok(postgres_ddl::build_add_column_sqls(
            database, table, request,
        ))
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_postgres_alter_column(request)?;
            postgres_ddl::preview_alter_column(&self.pool, database, table, request).await
        })
    }
}

impl SqliteDatabaseAdapter {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool_clone(&self) -> SqlitePool {
        self.pool.clone()
    }

    pub async fn close(&self) -> Result<(), String> {
        sqlite::close_pool(&self.pool).await
    }
}

impl DatabaseAdapter for SqliteDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::Sqlite
    }

    fn create_database<'a>(
        &'a self,
        _name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn drop_database<'a>(&'a self, _database: &'a str) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn rename_database<'a>(
        &'a self,
        _old_name: &'a str,
        _new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlite::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlite::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::add_column(&self.pool, database, table, request))
    }

    fn alter_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(SQLITE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::drop_column(&self.pool, database, table, column))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![sqlite::build_create_table_sql(database, request)?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(sqlite::build_rename_table_sql(database, old_name, new_name))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![sqlite::build_add_column_sql(
            database, table, request,
        )?])
    }

    fn alter_column_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(SQLITE_ALTER_COLUMN_UNSUPPORTED)
    }
}

impl SqlServerDatabaseAdapter {
    pub fn new(pool: SqlServerPool) -> Self {
        Self { pool }
    }

    pub fn pool_clone(&self) -> SqlServerPool {
        self.pool.clone()
    }

    pub fn close(&self) {
        let _ = &self.pool;
    }
}

impl DatabaseAdapter for SqlServerDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::SqlServer
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::create_schema(&self.pool, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_schema(&self.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::rename_schema(&self.pool, old_name, new_name))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(SQLSERVER_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlserver_write_unsupported_error())
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::add_column(&self.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::alter_column(&self.pool, database, table, request).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_column(
            &self.pool, database, table, column,
        ))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        let (create, after) = sqlserver_ddl::build_create_table_sqls(database, request)?;
        Ok(std::iter::once(create).chain(after).collect())
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(sqlserver_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(DatabasePoolHandle::sqlserver_write_unsupported_error())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column_type(&request.column_type)?;
        sqlserver_ddl::build_add_column_sqls(database, table, request)
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::preview_alter_column(&self.pool, database, table, request).await
        })
    }
}

impl ClickHouseDatabaseAdapter {
    pub fn new(handle: ClickHousePoolHandle) -> Self {
        Self { handle }
    }

    pub fn pool_clone(&self) -> ClickHousePoolHandle {
        self.handle.clone()
    }

    pub fn close(&self) {
        let _ = &self.handle;
    }
}

impl DatabaseAdapter for ClickHouseDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::ClickHouse
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::create_database(&self.handle.client, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::drop_database(&self.handle.client, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::rename_database(
            &self.handle.client,
            old_name,
            new_name,
        ))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::create_table(
            &self.handle.client,
            database,
            request,
        ))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::drop_table(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::truncate_table(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::rename_table(
            &self.handle.client,
            database,
            old_name,
            new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ENGINE_UNSUPPORTED)
    }

    fn add_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ADD_COLUMN_UNSUPPORTED)
    }

    fn alter_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn drop_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _column: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_DROP_COLUMN_UNSUPPORTED)
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![clickhouse_ddl::build_create_table_sql(
            database, request,
        )?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        clickhouse_ddl::build_rename_table_sql(database, old_name, new_name)
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(CLICKHOUSE_ENGINE_UNSUPPORTED.to_string())
    }

    fn add_column_sqls(
        &self,
        _database: &str,
        _table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        // 预览先报告列类型错误，执行则直接提示不支持。
        validate_column_type(&request.column_type)?;
        Err(CLICKHOUSE_ADD_COLUMN_UNSUPPORTED.to_string())
    }

    fn alter_column_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED)
    }
}
