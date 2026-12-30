pub mod adapter;
pub mod batch_update;
pub mod clickhouse;
pub mod clickhouse_ddl;
mod connect_error;
pub mod connection;
pub(crate) mod connection_change;
pub mod dialect;
pub mod exact_decimal;
pub(crate) mod metadata_batch;
mod mysql_column_definition;
pub mod mysql_ddl;
pub mod mysql_deferred_fields;
pub mod mysql_metadata;
pub mod mysql_objects;
pub mod mysql_query;
pub mod mysql_routines;
pub mod mysql_rows;
pub mod mysql_sql;
pub mod mysql_table_data;
pub mod mysql_triggers;
pub mod mysql_value;
pub mod postgres;
pub mod postgres_ddl;
pub mod postgres_error;
pub mod postgres_objects;
pub mod result_budget;
pub mod row_locator;
pub mod schema_compare;
pub mod schema_sync;
pub mod sql_execution;
pub mod sql_export;
pub mod sql_import;
pub mod sql_script;
pub(crate) mod sql_tokens;
pub mod sql_utils;
pub mod sqlite;
pub mod sqlserver;
pub mod sqlserver_ddl;
pub mod sqlserver_objects;
pub mod ssh_tunnel;
pub mod table_pagination;
pub mod table_query;
pub mod table_request;
pub mod tls;

#[cfg(test)]
mod adapter_tests;
pub mod data_tasks;
#[cfg(test)]
mod metadata_bench_tests;
#[cfg(test)]
mod metadata_clickhouse_tests;
#[cfg(test)]
mod metadata_mysql8_tests;
#[cfg(test)]
mod metadata_pg_pagination_tests;
#[cfg(test)]
mod metadata_pg_tests;
#[cfg(test)]
mod metadata_sqlserver_tests;
#[cfg(test)]
mod sqlserver_connect_tests;
#[cfg(test)]
mod sqlserver_edit_tests;
