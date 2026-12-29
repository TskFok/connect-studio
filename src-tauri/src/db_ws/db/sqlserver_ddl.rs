//! SQL Server DDL adapter：schema/table/column 管理语句构建与执行。
//!
//! 设计要点：
//! - 标识符统一通过 `sqlserver_id` 方括号转义。
//! - 列类型、extra、default 等裸 SQL 片段做白名单校验。
//! - SQL Server 不支持安全的列重排；`FIRST/AFTER` 直接拒绝。
//! - schema 重命名通过 `CREATE SCHEMA` + `ALTER SCHEMA ... TRANSFER` + `DROP SCHEMA`
//!   实现；对象列表一次性查询，不在遍历中查询 SQL。

use crate::db_ws::db::sql_utils::{
    is_numeric_default, sqlserver_id, sqlserver_str, validate_column_type,
};
use crate::db_ws::db::sqlserver::{normalize_sqlserver_error, SqlServerPool};
use crate::db_ws::models::types::{
    AddColumnRequest, AlterColumnRequest, ColumnInfo, CreateTableRequest, DatabaseType,
};
use sha2::{Digest, Sha256};

const SYSTEM_SCHEMAS: &[&str] = &[
    "sys",
    "information_schema",
    "db_owner",
    "db_accessadmin",
    "db_securityadmin",
    "db_ddladmin",
    "db_backupoperator",
    "db_datareader",
    "db_datawriter",
    "db_denydatareader",
    "db_denydatawriter",
];

pub fn validate_modifiable_schema_name(schema: &str) -> Result<(), String> {
    let s = schema.trim();
    if s.is_empty() {
        return Err("schema 名称不能为空".to_string());
    }
    let lower = s.to_ascii_lowercase();
    if SYSTEM_SCHEMAS.iter().any(|sys| *sys == lower) {
        return Err(format!("禁止修改系统 schema `{}`", s));
    }
    Ok(())
}

pub fn validate_new_schema_name(schema: &str) -> Result<(), String> {
    let s = schema.trim();
    if s.is_empty() {
        return Err("schema 名称不能为空".to_string());
    }
    if s.len() > 128 {
        return Err("schema 名称过长（SQL Server 标识符最长 128 字符）".to_string());
    }
    if !s
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '$')
    {
        return Err(
            "schema 名称只能包含字母、数字、下划线、连字符和 $（建议使用字母开头）".to_string(),
        );
    }
    validate_modifiable_schema_name(s)
}

fn n_str(value: &str) -> String {
    format!("N{}", sqlserver_str(value))
}

fn validate_default_fragment(default: &str) -> Result<(), String> {
    let d = default.trim();
    if d.is_empty() {
        return Ok(());
    }
    if d.len() > 512 {
        return Err("默认值过长".to_string());
    }
    let upper = d.to_ascii_uppercase();
    if d.contains(';')
        || d.contains("--")
        || d.contains("/*")
        || d.contains("*/")
        || upper.contains(" EXEC")
        || upper.starts_with("EXEC")
        || upper.contains("SP_EXECUTESQL")
        || upper.contains("XP_")
        || upper.contains("OPENROWSET")
        || upper.contains("OPENQUERY")
    {
        return Err("默认值包含不安全 SQL 片段".to_string());
    }
    Ok(())
}

/// 默认值是否为 `NULL`、数字或已知的函数，可不加引号直接使用。
pub(crate) fn is_raw_default(default: &str) -> bool {
    let d = default.trim();
    let upper = d.to_ascii_uppercase();
    if upper == "NULL" {
        return true;
    }
    if is_numeric_default(d) {
        return true;
    }
    matches!(
        upper.as_str(),
        "CURRENT_TIMESTAMP"
            | "GETDATE()"
            | "SYSDATETIME()"
            | "SYSUTCDATETIME()"
            | "SYSDATETIMEOFFSET()"
            | "NEWID()"
            | "NEWSEQUENTIALID()"
    )
}

/// 去掉包住整个表达式的括号；字符串字面量和带引号标识符内的括号不参与配对。
pub(crate) fn strip_outer_parentheses(mut value: &str) -> &str {
    value = value.trim();
    while wrapping_parentheses_end(value).is_some_and(|end| end + 1 == value.len()) {
        value = value[1..value.len() - 1].trim();
    }
    value
}

fn wrapping_parentheses_end(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return None;
    }
    let mut depth = 0_u32;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            quote @ (b'\'' | b'"' | b'[') => {
                let close = if quote == b'[' { b']' } else { quote };
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == close {
                        if bytes.get(index + 1) == Some(&close) {
                            index += 2;
                            continue;
                        }
                        break;
                    }
                    index += 1;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// 是否为单个完整的字符串字面量，如 `'a'`、`N'it''s'`。
fn is_string_literal(value: &str) -> bool {
    value
        .strip_prefix(['N', 'n'])
        .unwrap_or(value)
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
        .is_some_and(|inner| !inner.replace("''", "").contains('\''))
}

/// 外层括号内的内容是否为表达式，如 `dateadd(day,1,getdate())`、`$0.5`、`0x00`。
/// 默认值不能引用列，因此 `a`、`24 hours` 这类只有单词的内容不可能是表达式。
fn has_expression_syntax(inner: &str) -> bool {
    let upper = inner.to_ascii_uppercase();
    inner.contains(['(', '\''])
        || upper.starts_with("0X")
        || upper.starts_with("NEXT VALUE FOR ")
        || matches!(
            upper.as_str(),
            "CURRENT_USER" | "SESSION_USER" | "SYSTEM_USER"
        )
        || (inner.contains(|c: char| c.is_ascii_digit()) && !inner.contains(char::is_alphabetic))
}

/// 数据库返回的定义带有外层括号，如 `(N'a')`、`((1))`，编辑后会原样传回；
/// 其中的字面量和已知表达式直接使用，带外层括号的其他表达式保留一层括号，
/// 其余内容按普通文本加引号。
fn default_sql(default_value: &Option<String>) -> Result<Option<String>, String> {
    let Some(default) = default_value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    validate_default_fragment(default)?;
    let expression = strip_outer_parentheses(default);
    let sql = if is_raw_default(expression) || is_string_literal(expression) {
        expression.to_string()
    } else if expression.len() < default.len() && has_expression_syntax(expression) {
        format!("({expression})")
    } else {
        n_str(default)
    };
    Ok(Some(sql))
}

fn no_type_args(args: Option<&str>) -> Result<(), String> {
    if args.is_some() {
        return Err("该 SQL Server 列类型不支持长度或精度参数".to_string());
    }
    Ok(())
}

fn parse_type_parts(column_type: &str) -> Result<(&str, Option<&str>), String> {
    let t = column_type.trim();
    if let Some(open) = t.find('(') {
        if !t.ends_with(')') || t[open + 1..t.len() - 1].contains('(') {
            return Err("SQL Server 列类型格式不正确".to_string());
        }
        let base = t[..open].trim();
        let args = t[open + 1..t.len() - 1].trim();
        if base.is_empty() || args.is_empty() {
            return Err("SQL Server 列类型格式不正确".to_string());
        }
        return Ok((base, Some(args)));
    }
    if t.contains(')') {
        return Err("SQL Server 列类型格式不正确".to_string());
    }
    Ok((t, None))
}

fn parse_u16(value: &str, label: &str) -> Result<u16, String> {
    value
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("SQL Server 列类型{}必须是数字", label))
}

fn validate_integer_arg(args: Option<&str>, min: u16, max: u16, label: &str) -> Result<(), String> {
    let Some(args) = args else {
        return Ok(());
    };
    let n = parse_u16(args, label)?;
    if n < min || n > max {
        return Err(format!(
            "SQL Server 列类型{}必须在 {} 到 {} 之间",
            label, min, max
        ));
    }
    Ok(())
}

fn validate_length_arg(args: Option<&str>, max: u16, allow_max: bool) -> Result<(), String> {
    let Some(args) = args else {
        return Ok(());
    };
    if allow_max && args.eq_ignore_ascii_case("max") {
        return Ok(());
    }
    let len = parse_u16(args, "长度")?;
    if len == 0 || len > max {
        return Err(format!("SQL Server 列类型长度必须在 1 到 {} 之间", max));
    }
    Ok(())
}

fn validate_decimal_args(args: Option<&str>) -> Result<(), String> {
    let Some(args) = args else {
        return Ok(());
    };
    let parts = args.split(',').map(str::trim).collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 2 || parts.iter().any(|part| part.is_empty()) {
        return Err("SQL Server decimal/numeric 精度格式不正确".to_string());
    }
    let precision = parse_u16(parts[0], "精度")?;
    if precision == 0 || precision > 38 {
        return Err("SQL Server decimal/numeric 精度必须在 1 到 38 之间".to_string());
    }
    if parts.len() == 2 {
        let scale = parse_u16(parts[1], "小数位")?;
        if scale > precision {
            return Err("SQL Server decimal/numeric 小数位不能大于精度".to_string());
        }
    }
    Ok(())
}

fn validate_sqlserver_column_type(column_type: &str) -> Result<(), String> {
    validate_column_type(DatabaseType::SqlServer, column_type)?;
    let (base, args) = parse_type_parts(column_type)?;
    let base = base.to_ascii_lowercase();
    match base.as_str() {
        "bigint" | "int" | "smallint" | "tinyint" | "bit" | "money" | "smallmoney" | "real"
        | "date" | "datetime" | "smalldatetime" | "uniqueidentifier" | "rowversion"
        | "timestamp" | "xml" => no_type_args(args),
        "decimal" | "numeric" => validate_decimal_args(args),
        "float" => validate_integer_arg(args, 1, 53, "精度"),
        "char" | "binary" => validate_length_arg(args, 8000, false),
        "varchar" | "varbinary" => validate_length_arg(args, 8000, true),
        "nchar" => validate_length_arg(args, 4000, false),
        "nvarchar" => validate_length_arg(args, 4000, true),
        "time" | "datetime2" | "datetimeoffset" => validate_integer_arg(args, 0, 7, "精度"),
        _ => Err("SQL Server 列类型不在允许的白名单中".to_string()),
    }
}

/// 接受 `COLLATE` 子句的内置字符类型。
fn supports_collation(column_type: &str) -> bool {
    parse_type_parts(column_type).is_ok_and(|(base, _)| {
        matches!(
            base.to_ascii_lowercase().as_str(),
            "char" | "varchar" | "nchar" | "nvarchar"
        )
    })
}

/// 用于判断默认值是否变化：忽略外层括号以及关键字、函数名的大小写，字符串内容保持原样。
fn normalize_default(default: Option<&str>) -> String {
    let mut in_string = false;
    strip_outer_parentheses(default.unwrap_or(""))
        .chars()
        .map(|character| {
            if character == '\'' {
                in_string = !in_string;
            }
            if in_string {
                character
            } else {
                character.to_ascii_lowercase()
            }
        })
        .collect()
}

fn validate_extra(extra: &str) -> Result<bool, String> {
    let e = extra.trim();
    if e.is_empty() {
        return Ok(false);
    }
    let compact = e.replace(' ', "").to_ascii_lowercase();
    if compact == "identity" || compact == "identity(1,1)" {
        return Ok(true);
    }
    Err("SQL Server 仅支持 identity 作为列额外属性".to_string())
}

fn build_column_definition(
    column_type: &str,
    nullable: bool,
    default_value: &Option<String>,
    extra: &str,
) -> Result<String, String> {
    validate_sqlserver_column_type(column_type)?;
    let identity = validate_extra(extra)?;
    let mut parts = vec![column_type.trim().to_string()];
    if identity {
        parts.push("IDENTITY(1,1)".to_string());
    }
    parts.push(if nullable { "NULL" } else { "NOT NULL" }.to_string());
    if let Some(default) = default_sql(default_value)? {
        parts.push(format!("DEFAULT {}", default));
    }
    Ok(parts.join(" "))
}

pub fn build_create_schema_sql(schema: &str) -> String {
    format!("CREATE SCHEMA {}", sqlserver_id(schema))
}

pub fn build_drop_schema_sql(schema: &str) -> String {
    format!("DROP SCHEMA {}", sqlserver_id(schema))
}

/// 可在 schema 之间单独转移的对象。
pub struct SchemaObject {
    /// `ALTER SCHEMA ... TRANSFER` 的实体类前缀，如 `TYPE::`；普通对象为空。
    class_prefix: String,
    name: String,
}

pub fn build_rename_schema_sqls(
    old: &str,
    new: &str,
    objects: &[SchemaObject],
) -> Result<Vec<String>, String> {
    validate_modifiable_schema_name(old)?;
    validate_new_schema_name(new)?;
    let mut sqls = vec![build_create_schema_sql(new)];
    sqls.extend(objects.iter().map(|object| {
        format!(
            "ALTER SCHEMA {} TRANSFER {}{}.{}",
            sqlserver_id(new),
            object.class_prefix,
            sqlserver_id(old),
            sqlserver_id(&object.name)
        )
    }));
    sqls.push(build_drop_schema_sql(old));
    Ok(sqls)
}

fn stable_constraint_name(prefix: &str, parts: &[&str]) -> String {
    let raw = format!("{}_{}", prefix, parts.join("_"));
    let safe = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    if parts.len() == 1 && safe == raw && safe.chars().count() <= 128 {
        return safe;
    }
    let identity = format!("{}\0{}", prefix, parts.join("\0"));
    let digest = format!("{:x}", Sha256::digest(identity.as_bytes()));
    let suffix = format!("_{}", &digest[..12]);
    let base = safe
        .chars()
        .take(128 - suffix.chars().count())
        .collect::<String>();
    format!("{base}{suffix}")
}

pub(crate) fn primary_key_constraint_name(table: &str) -> String {
    stable_constraint_name("PK", &[table])
}

pub(crate) fn default_constraint_name(table: &str, column: &str) -> String {
    stable_constraint_name("DF", &[table, column])
}

pub fn build_create_table_sqls(
    schema: &str,
    request: &CreateTableRequest,
) -> Result<(String, Vec<String>), String> {
    if request.columns.is_empty() {
        return Err("至少需要定义一个列".to_string());
    }

    let mut parts = Vec::with_capacity(request.columns.len() + 1);
    let mut after_sqls = Vec::new();
    for col in &request.columns {
        let def = build_column_definition(
            &col.column_type,
            col.nullable,
            &col.default_value,
            &col.extra,
        )?;
        parts.push(format!("  {} {}", sqlserver_id(&col.name), def));
        if !col.comment.trim().is_empty() {
            after_sqls.push(build_upsert_column_comment_sql(
                schema,
                &request.table_name,
                &col.name,
                &col.comment,
            ));
        }
    }

    if !request.primary_keys.is_empty() {
        let pk_cols = request
            .primary_keys
            .iter()
            .map(|c| sqlserver_id(c))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!(
            "  CONSTRAINT {} PRIMARY KEY ({})",
            sqlserver_id(&primary_key_constraint_name(&request.table_name)),
            pk_cols
        ));
    }

    if !request.comment.trim().is_empty() {
        after_sqls.push(build_upsert_table_comment_sql(
            schema,
            &request.table_name,
            &request.comment,
        ));
    }

    Ok((
        format!(
            "CREATE TABLE {}.{} (\n{}\n)",
            sqlserver_id(schema),
            sqlserver_id(&request.table_name),
            parts.join(",\n")
        ),
        after_sqls,
    ))
}

pub fn build_drop_table_sql(schema: &str, table: &str) -> String {
    format!(
        "DROP TABLE {}.{}",
        sqlserver_id(schema),
        sqlserver_id(table)
    )
}

pub fn build_truncate_table_sql(schema: &str, table: &str) -> String {
    format!(
        "TRUNCATE TABLE {}.{}",
        sqlserver_id(schema),
        sqlserver_id(table)
    )
}

pub fn build_delete_all_rows_sql(schema: &str, table: &str) -> String {
    format!(
        "DELETE FROM {}.{}",
        sqlserver_id(schema),
        sqlserver_id(table)
    )
}

pub fn build_clear_table_sql(schema: &str, table: &str, can_truncate: bool) -> String {
    if can_truncate {
        build_truncate_table_sql(schema, table)
    } else {
        build_delete_all_rows_sql(schema, table)
    }
}

pub fn build_rename_table_sql(schema: &str, old: &str, new: &str) -> String {
    format!(
        "EXEC sp_rename {}, {}",
        n_str(&format!("{}.{}", sqlserver_id(schema), sqlserver_id(old))),
        n_str(new)
    )
}

pub fn build_add_column_sqls(
    schema: &str,
    table: &str,
    request: &AddColumnRequest,
) -> Result<Vec<String>, String> {
    if request.after_column.is_some() {
        return Err("SQL Server 不支持指定新增列位置".to_string());
    }
    let def = build_column_definition(
        &request.column_type,
        request.nullable,
        &request.default_value,
        &request.extra,
    )?;
    let mut sqls = vec![format!(
        "ALTER TABLE {}.{} ADD {} {}",
        sqlserver_id(schema),
        sqlserver_id(table),
        sqlserver_id(&request.name),
        def
    )];
    if !request.comment.trim().is_empty() {
        sqls.push(build_upsert_column_comment_sql(
            schema,
            table,
            &request.name,
            &request.comment,
        ));
    }
    Ok(sqls)
}

pub fn build_drop_column_sql(schema: &str, table: &str, column: &str) -> String {
    build_transaction_batch(&format!(
        "{}\nALTER TABLE {}.{} DROP COLUMN {};",
        build_drop_default_constraint_sql(schema, table, column),
        sqlserver_id(schema),
        sqlserver_id(table),
        sqlserver_id(column)
    ))
}

/// 把多条语句包装为自带事务的批次，任一语句失败时全部回滚并抛出原始错误。
fn build_transaction_batch(body: &str) -> String {
    format!(
        "SET XACT_ABORT ON;\n\
         BEGIN TRY\n\
           BEGIN TRANSACTION;\n\
         {body}\n\
           COMMIT TRANSACTION;\n\
         END TRY\n\
         BEGIN CATCH\n\
           IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;\n\
           THROW;\n\
         END CATCH"
    )
}

/// 结构同步会把多列的变更合并到同一批次，变量名须按列区分，避免重复声明。
fn column_variable_suffix(table: &str, column: &str) -> String {
    let constraint_name = default_constraint_name(table, column);
    constraint_name[constraint_name.len() - 12..].to_string()
}

/// 定位指定列默认值约束的 `FROM ... WHERE ...`，约束别名为 `dc`。
fn default_constraint_source_sql(schema: &str, table: &str, column: &str) -> String {
    format!(
        "FROM sys.default_constraints dc\n\
         JOIN sys.columns c ON c.object_id = dc.parent_object_id AND c.column_id = dc.parent_column_id\n\
         JOIN sys.objects o ON o.object_id = dc.parent_object_id\n\
         JOIN sys.schemas s ON s.schema_id = o.schema_id\n\
         WHERE s.name = {} AND o.name = {} AND c.name = {}",
        n_str(schema),
        n_str(table),
        n_str(column)
    )
}

pub fn build_drop_default_constraint_sql(schema: &str, table: &str, column: &str) -> String {
    let digest = column_variable_suffix(table, column);
    // EXEC(...) 内只能拼接字面量和变量，不能调用函数，因此先把完整语句存入变量。
    format!(
        "DECLARE @dropDefault_{digest} nvarchar(max);\n\
         SELECT @dropDefault_{digest} = {} + QUOTENAME(dc.name)\n\
         {};\n\
         IF @dropDefault_{digest} IS NOT NULL EXEC(@dropDefault_{digest});",
        n_str(&format!(
            "ALTER TABLE {}.{} DROP CONSTRAINT ",
            sqlserver_id(schema),
            sqlserver_id(table)
        )),
        default_constraint_source_sql(schema, table, column)
    )
}

/// 重建默认值约束时的命名方式。
#[derive(Clone, Copy)]
pub(crate) enum DefaultConstraintName<'a> {
    /// 未指定：新增约束时使用稳定的生成名，随类型变更重建时沿用原命名方式。
    Unspecified,
    /// 由系统命名。
    System,
    Named(&'a str),
}

fn build_add_default_constraint_sql(
    schema: &str,
    table: &str,
    column: &str,
    default_value: &Option<String>,
    constraint_name: DefaultConstraintName<'_>,
) -> Result<Option<String>, String> {
    let Some(default) = default_sql(default_value)? else {
        return Ok(None);
    };
    let constraint = |name: &str| format!("CONSTRAINT {} ", sqlserver_id(name));
    let constraint = match constraint_name {
        DefaultConstraintName::Unspecified => constraint(&default_constraint_name(table, column)),
        DefaultConstraintName::System => String::new(),
        DefaultConstraintName::Named(name) => constraint(name),
    };
    Ok(Some(format!(
        "ALTER TABLE {}.{} ADD {}DEFAULT {} FOR {}",
        sqlserver_id(schema),
        sqlserver_id(table),
        constraint,
        default,
        sqlserver_id(column)
    )))
}

fn build_replace_default_constraint_sql(
    schema: &str,
    table: &str,
    column: &str,
    add_default: Option<String>,
) -> String {
    let add_default = add_default.map(|sql| format!("{sql};")).unwrap_or_default();
    build_transaction_batch(&format!(
        "{}\n{}",
        build_drop_default_constraint_sql(schema, table, column),
        add_default
    ))
}

/// 默认值约束会阻止更换类型，仅在同一存储类型内调整长度、精度或可空性时除外。
/// 与 `(max)` 互换、`float` 精度跨越 24 都会改变存储类型。
fn type_change_requires_default_rebuild(current: &str, target: &str) -> bool {
    let storage_type = |column_type: &str| {
        let (base, args) = parse_type_parts(column_type).ok()?;
        let base = base.to_ascii_lowercase();
        let precision = args.and_then(|args| args.parse::<u16>().ok());
        if base == "float" && precision.is_some_and(|precision| precision <= 24) {
            return Some(("real".to_string(), false));
        }
        let is_max = args.is_some_and(|args| args.eq_ignore_ascii_case("max"));
        Some((base, is_max))
    };
    match (storage_type(current), storage_type(target)) {
        (Some(current), Some(target)) => current != target,
        _ => true,
    }
}

/// 改类型后重建默认值约束时使用的定义。
enum RebuiltDefault {
    /// 沿用数据库中的原定义，不经过客户端转换。
    Unchanged,
    /// 替换为新的默认值；`None` 表示清除。
    Changed(Option<String>),
}

/// 在同一批次内删除默认值约束、修改列类型并重建约束。
/// 未指定命名方式时，用户命名的约束沿用原名，系统命名的约束仍由系统命名。
fn build_alter_column_with_default_sql(
    schema: &str,
    table: &str,
    column: &str,
    alter_column: &str,
    default: RebuiltDefault,
    constraint_name: DefaultConstraintName<'_>,
) -> String {
    let drop_default = build_drop_default_constraint_sql(schema, table, column);
    let definition = match default {
        RebuiltDefault::Unchanged => "dc.definition".to_string(),
        RebuiltDefault::Changed(Some(default)) => n_str(&default),
        RebuiltDefault::Changed(None) => {
            return build_transaction_batch(&format!("{drop_default}\n{alter_column};"))
        }
    };
    let name = match constraint_name {
        DefaultConstraintName::Named(name) => n_str(&format!("CONSTRAINT {} ", sqlserver_id(name))),
        DefaultConstraintName::System => n_str(""),
        DefaultConstraintName::Unspecified => "CASE dc.is_system_named WHEN 1 THEN N'' \
                 ELSE N'CONSTRAINT ' + QUOTENAME(dc.name) + N' ' END"
            .to_string(),
    };
    let variable = format!("@addDefault_{}", column_variable_suffix(table, column));
    build_transaction_batch(&format!(
        "DECLARE {variable} nvarchar(max);\n\
         SELECT {variable} = {} + {name} + N'DEFAULT ' + {definition} + {}\n\
         {};\n\
         {drop_default}\n\
         {alter_column};\n\
         IF {variable} IS NOT NULL EXEC({variable});",
        n_str(&format!(
            "ALTER TABLE {}.{} ADD ",
            sqlserver_id(schema),
            sqlserver_id(table)
        )),
        n_str(&format!(" FOR {}", sqlserver_id(column))),
        default_constraint_source_sql(schema, table, column)
    ))
}

pub fn build_alter_column_sqls(
    schema: &str,
    table: &str,
    current: &ColumnInfo,
    collation: Option<&str>,
    request: &AlterColumnRequest,
) -> Result<Vec<String>, String> {
    build_alter_column_sqls_with_default_constraint_name(
        schema,
        table,
        current,
        collation,
        request,
        DefaultConstraintName::Unspecified,
    )
}

/// `collation` 是列当前的排序规则。`ALTER COLUMN` 省略 `COLLATE` 时会改用数据库默认值，
/// 因此新类型支持排序规则时总是写出原值。
pub(crate) fn build_alter_column_sqls_with_default_constraint_name(
    schema: &str,
    table: &str,
    current: &ColumnInfo,
    collation: Option<&str>,
    request: &AlterColumnRequest,
    default_constraint_name: DefaultConstraintName<'_>,
) -> Result<Vec<String>, String> {
    if request.is_primary.is_some() {
        return Err(
            "SQL Server 暂不支持通过修改列入口调整主键，请使用专门的索引/约束管理功能".to_string(),
        );
    }
    if request.column_placement.is_some() {
        return Err("SQL Server 不支持调整列顺序".to_string());
    }
    if (validate_extra(&request.extra)? || current.extra.to_ascii_lowercase().contains("identity"))
        && !current.extra.eq_ignore_ascii_case(request.extra.trim())
    {
        return Err("SQL Server 不支持通过 ALTER COLUMN 修改 identity 属性".to_string());
    }

    let mut sqls = Vec::new();
    let target_name = if request.new_name.trim().is_empty() {
        request.old_name.clone()
    } else {
        request.new_name.clone()
    };

    if request.old_name != target_name {
        sqls.push(format!(
            "EXEC sp_rename {}, {}, N'COLUMN'",
            n_str(&format!(
                "{}.{}.{}",
                sqlserver_id(schema),
                sqlserver_id(table),
                sqlserver_id(&request.old_name)
            )),
            n_str(&target_name)
        ));
    }

    let default_changed = normalize_default(request.default_value.as_deref())
        != normalize_default(current.default_value.as_deref());
    let mut default_rebuilt = false;
    if request.column_type.trim() != current.column_type || request.nullable != current.nullable {
        validate_sqlserver_column_type(&request.column_type)?;
        // 排序规则名不能加引号。
        let collate = collation
            .filter(|_| supports_collation(&request.column_type))
            .map(|collation| format!(" COLLATE {collation}"))
            .unwrap_or_default();
        let alter_column = format!(
            "ALTER TABLE {}.{} ALTER COLUMN {} {}{} {}",
            sqlserver_id(schema),
            sqlserver_id(table),
            sqlserver_id(&target_name),
            request.column_type.trim(),
            collate,
            if request.nullable { "NULL" } else { "NOT NULL" }
        );
        default_rebuilt = current.default_value.is_some()
            && type_change_requires_default_rebuild(&current.column_type, &request.column_type);
        sqls.push(if default_rebuilt {
            let default = if default_changed {
                RebuiltDefault::Changed(default_sql(&request.default_value)?)
            } else {
                RebuiltDefault::Unchanged
            };
            build_alter_column_with_default_sql(
                schema,
                table,
                &target_name,
                &alter_column,
                default,
                default_constraint_name,
            )
        } else {
            alter_column
        });
    }

    if default_changed && !default_rebuilt {
        let add_default = build_add_default_constraint_sql(
            schema,
            table,
            &target_name,
            &request.default_value,
            default_constraint_name,
        )?;
        sqls.push(build_replace_default_constraint_sql(
            schema,
            table,
            &target_name,
            add_default,
        ));
    }

    if request.comment != current.comment {
        sqls.push(build_upsert_column_comment_sql(
            schema,
            table,
            &target_name,
            &request.comment,
        ));
    }

    Ok(sqls)
}

pub fn build_upsert_table_comment_sql(schema: &str, table: &str, comment: &str) -> String {
    format!(
        "IF EXISTS (SELECT 1 FROM sys.extended_properties ep \
          JOIN sys.objects o ON o.object_id = ep.major_id \
          JOIN sys.schemas s ON s.schema_id = o.schema_id \
          WHERE ep.class = 1 AND ep.minor_id = 0 AND ep.name = N'MS_Description' \
            AND s.name = {} AND o.name = {}) \
         EXEC sys.sp_updateextendedproperty @name=N'MS_Description', @value = {}, \
           @level0type=N'SCHEMA', @level0name={}, @level1type=N'TABLE', @level1name={}; \
         ELSE \
         EXEC sys.sp_addextendedproperty @name=N'MS_Description', @value = {}, \
           @level0type=N'SCHEMA', @level0name={}, @level1type=N'TABLE', @level1name={};",
        n_str(schema),
        n_str(table),
        n_str(comment),
        n_str(schema),
        n_str(table),
        n_str(comment),
        n_str(schema),
        n_str(table)
    )
}

pub fn build_upsert_column_comment_sql(
    schema: &str,
    table: &str,
    column: &str,
    comment: &str,
) -> String {
    format!(
        "IF EXISTS (SELECT 1 FROM sys.extended_properties ep \
          JOIN sys.objects o ON o.object_id = ep.major_id \
          JOIN sys.schemas s ON s.schema_id = o.schema_id \
          JOIN sys.columns c ON c.object_id = o.object_id AND c.column_id = ep.minor_id \
          WHERE ep.class = 1 AND ep.name = N'MS_Description' \
            AND s.name = {} AND o.name = {} AND c.name = {}) \
         EXEC sys.sp_updateextendedproperty @name=N'MS_Description', @value = {}, \
           @level0type=N'SCHEMA', @level0name={}, @level1type=N'TABLE', @level1name={}, \
           @level2type=N'COLUMN', @level2name={}; \
         ELSE \
         EXEC sys.sp_addextendedproperty @name=N'MS_Description', @value = {}, \
           @level0type=N'SCHEMA', @level0name={}, @level1type=N'TABLE', @level1name={}, \
           @level2type=N'COLUMN', @level2name={};",
        n_str(schema),
        n_str(table),
        n_str(column),
        n_str(comment),
        n_str(schema),
        n_str(table),
        n_str(column),
        n_str(comment),
        n_str(schema),
        n_str(table),
        n_str(column)
    )
}

async fn execute_batch(
    client: &mut bb8_tiberius::rt::Client,
    sql: &str,
) -> Result<(), tiberius::error::Error> {
    client.simple_query(sql).await?.into_results().await?;
    Ok(())
}

/// 依次执行 DDL；多条语句放在同一事务内，任一语句失败或执行被取消时全部回滚。
/// 每条语句单独发送，因为 `CREATE SCHEMA` 必须是批处理的第一条语句。
pub(in crate::db_ws) async fn run_sqls(
    pool: &SqlServerPool,
    action: &str,
    sqls: &[String],
) -> Result<(), String> {
    let mut pooled = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    // 单条语句已是原子操作；内存优化表等 DDL 不允许在用户事务中执行，因此保持自动提交。
    if let [sql] = sqls {
        return execute_batch(&mut pooled, sql)
            .await
            .map_err(|e| normalize_sqlserver_error(action, e.to_string()));
    }

    // 事务正常结束后才归还连接；提前返回或被取消时连接随 client 关闭，由服务端回滚。
    let mut client = pooled.take();
    let result = async {
        execute_batch(&mut client, "BEGIN TRANSACTION").await?;
        for sql in sqls {
            execute_batch(&mut client, sql).await?;
        }
        Ok(())
    }
    .await;
    // 自带事务的批次失败时会连同外层事务一起回滚，因此回滚前先检查 @@TRANCOUNT。
    let finish_sql = if result.is_ok() {
        "COMMIT TRANSACTION"
    } else {
        "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION"
    };
    let finished = execute_batch(&mut client, finish_sql).await;
    if finished.is_ok() {
        pooled.restore(client);
    }
    result
        .and(finished)
        .map_err(|e| normalize_sqlserver_error(action, e.to_string()))
}

pub async fn create_schema(pool: &SqlServerPool, schema: &str) -> Result<(), String> {
    validate_new_schema_name(schema)?;
    run_sqls(pool, "创建 schema 失败", &[build_create_schema_sql(schema)]).await
}

pub async fn drop_schema(pool: &SqlServerPool, schema: &str) -> Result<(), String> {
    validate_modifiable_schema_name(schema)?;
    run_sqls(pool, "删除 schema 失败", &[build_drop_schema_sql(schema)]).await
}

async fn list_schema_objects(
    pool: &SqlServerPool,
    schema: &str,
) -> Result<Vec<SchemaObject>, String> {
    let mut client = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    // 触发器、约束等从属对象（parent_object_id 不为 0）随所属对象转移，不能单独转移。
    let sql = format!(
        "SELECT N'' AS class_prefix, o.name \
         FROM sys.objects o \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = {0} AND o.is_ms_shipped = 0 AND o.parent_object_id = 0 \
         UNION ALL \
         SELECT N'TYPE::', t.name \
         FROM sys.types t \
         JOIN sys.schemas s ON s.schema_id = t.schema_id \
         WHERE s.name = {0} AND t.is_user_defined = 1 \
         UNION ALL \
         SELECT N'XML SCHEMA COLLECTION::', x.name \
         FROM sys.xml_schema_collections x \
         JOIN sys.schemas s ON s.schema_id = x.schema_id \
         WHERE s.name = {0} \
         ORDER BY class_prefix, name",
        n_str(schema)
    );
    let rows = client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error("查询 schema 对象失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取 schema 对象失败", e.to_string()))?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some(SchemaObject {
                class_prefix: row.get::<&str, _>("class_prefix")?.to_string(),
                name: row.get::<&str, _>("name")?.to_string(),
            })
        })
        .collect())
}

pub async fn rename_schema(pool: &SqlServerPool, old: &str, new: &str) -> Result<(), String> {
    let objects = list_schema_objects(pool, old).await?;
    let sqls = build_rename_schema_sqls(old, new, &objects)?;
    run_sqls(pool, "重命名 schema 失败", &sqls).await
}

pub async fn create_table(
    pool: &SqlServerPool,
    schema: &str,
    request: &CreateTableRequest,
) -> Result<(), String> {
    let (create_sql, after_sqls) = build_create_table_sqls(schema, request)?;
    let mut sqls = vec![create_sql];
    sqls.extend(after_sqls);
    run_sqls(pool, "新建表失败", &sqls).await
}

pub async fn drop_table(pool: &SqlServerPool, schema: &str, table: &str) -> Result<(), String> {
    run_sqls(pool, "删除表失败", &[build_drop_table_sql(schema, table)]).await
}

async fn table_can_truncate(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
) -> Result<bool, String> {
    let mut client = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    // type 是 char(2)，不去掉补齐的空格会得到 "U "。
    let sql = format!(
        "SELECT RTRIM(o.type) AS object_type, \
                CAST(CASE WHEN EXISTS ( \
                  SELECT 1 FROM sys.foreign_keys fk \
                  WHERE fk.referenced_object_id = o.object_id \
                ) THEN 1 ELSE 0 END AS bit) AS has_foreign_key_references \
         FROM sys.objects o \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = {} AND o.name = {} AND o.type IN ('U', 'V')",
        n_str(schema),
        n_str(table)
    );
    let row = client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error("查询表清空条件失败", e.to_string()))?
        .into_row()
        .await
        .map_err(|e| normalize_sqlserver_error("读取表清空条件失败", e.to_string()))?;
    let Some(row) = row else {
        return Err(format!("SQL Server 表 `{}`.`{}` 不存在", schema, table));
    };
    let object_type = row.get::<&str, _>("object_type").unwrap_or("");
    if object_type == "V" {
        return Err("SQL Server 视图不支持清空表操作".to_string());
    }
    if object_type != "U" {
        return Err(format!("SQL Server 表 `{}`.`{}` 不存在", schema, table));
    }
    Ok(!row
        .get::<bool, _>("has_foreign_key_references")
        .unwrap_or(false))
}

pub async fn truncate_table(pool: &SqlServerPool, schema: &str, table: &str) -> Result<(), String> {
    let can_truncate = table_can_truncate(pool, schema, table).await?;
    run_sqls(
        pool,
        "清空表失败",
        &[build_clear_table_sql(schema, table, can_truncate)],
    )
    .await
}

pub async fn rename_table(
    pool: &SqlServerPool,
    schema: &str,
    old: &str,
    new: &str,
) -> Result<(), String> {
    run_sqls(
        pool,
        "重命名表失败",
        &[build_rename_table_sql(schema, old, new)],
    )
    .await
}

pub async fn add_column(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    request: &AddColumnRequest,
) -> Result<(), String> {
    let sqls = build_add_column_sqls(schema, table, request)?;
    run_sqls(pool, "新增列失败", &sqls).await
}

pub async fn drop_column(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    column: &str,
) -> Result<(), String> {
    run_sqls(
        pool,
        "删除列失败",
        &[build_drop_column_sql(schema, table, column)],
    )
    .await
}

async fn column_collation(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    column: &str,
) -> Result<Option<String>, String> {
    let mut client = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    let sql = format!(
        "SELECT c.collation_name \
         FROM sys.columns c \
         JOIN sys.objects o ON o.object_id = c.object_id \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = {} AND o.name = {} AND c.name = {}",
        n_str(schema),
        n_str(table),
        n_str(column)
    );
    let row = client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error("查询列排序规则失败", e.to_string()))?
        .into_row()
        .await
        .map_err(|e| normalize_sqlserver_error("读取列排序规则失败", e.to_string()))?;
    Ok(row.and_then(|row| row.get::<&str, _>("collation_name").map(str::to_string)))
}

/// 只读取元数据，不执行 DDL；实际执行复用这份计划。
pub async fn preview_alter_column(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    request: &AlterColumnRequest,
) -> Result<Vec<String>, String> {
    let columns = crate::db_ws::db::sqlserver::get_table_structure(pool, schema, table).await?;
    let current = columns
        .into_iter()
        .find(|c| c.name == request.old_name)
        .ok_or_else(|| format!("列 `{}` 不存在", request.old_name))?;
    let collation = column_collation(pool, schema, table, &request.old_name).await?;
    build_alter_column_sqls(schema, table, &current, collation.as_deref(), request)
}

pub async fn alter_column(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    request: &AlterColumnRequest,
) -> Result<(), String> {
    let sqls = preview_alter_column(pool, schema, table, request).await?;
    if sqls.is_empty() {
        return Ok(());
    }
    run_sqls(pool, "修改列失败", &sqls).await
}

#[cfg(test)]
#[path = "sqlserver_ddl_transaction_tests.rs"]
mod transaction_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{
        AddColumnRequest, AlterColumnRequest, ColumnInfo, CreateTableColumnDef, CreateTableRequest,
    };

    fn col(
        name: &str,
        ty: &str,
        nullable: bool,
        default: Option<&str>,
        extra: &str,
        comment: &str,
    ) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            column_type: ty.to_string(),
            nullable,
            key: String::new(),
            default_value: default.map(str::to_string),
            extra: extra.to_string(),
            comment: comment.to_string(),
        }
    }

    #[test]
    fn schema_sql_uses_bracket_identifiers_and_system_schema_guard() {
        assert_eq!(build_create_schema_sql("app"), "CREATE SCHEMA [app]");
        assert_eq!(
            build_rename_schema_sqls(
                "old]name",
                "new",
                &[("", "users"), ("TYPE::", "co]de")].map(|(class_prefix, name)| SchemaObject {
                    class_prefix: class_prefix.to_string(),
                    name: name.to_string(),
                })
            )
            .unwrap(),
            vec![
                "CREATE SCHEMA [new]".to_string(),
                "ALTER SCHEMA [new] TRANSFER [old]]name].[users]".to_string(),
                "ALTER SCHEMA [new] TRANSFER TYPE::[old]]name].[co]]de]".to_string(),
                "DROP SCHEMA [old]]name]".to_string(),
            ]
        );
        assert!(validate_modifiable_schema_name("sys").is_err());
        assert!(validate_modifiable_schema_name("INFORMATION_SCHEMA").is_err());
        assert!(validate_new_schema_name("app_schema").is_ok());
        assert!(validate_new_schema_name("a;b").is_err());
    }

    #[test]
    fn create_table_supports_identity_defaults_primary_key_and_comments() {
        let request = CreateTableRequest {
            table_name: "users".to_string(),
            columns: vec![
                CreateTableColumnDef {
                    name: "id".to_string(),
                    column_type: "bigint".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "identity".to_string(),
                    comment: "主键".to_string(),
                },
                CreateTableColumnDef {
                    name: "name".to_string(),
                    column_type: "nvarchar(255)".to_string(),
                    nullable: false,
                    default_value: Some("guest".to_string()),
                    extra: "".to_string(),
                    comment: "用户名".to_string(),
                },
            ],
            primary_keys: vec!["id".to_string()],
            engine: "".to_string(),
            order_by: None,
            comment: "用户表".to_string(),
        };

        let (create_sql, after_sqls) = build_create_table_sqls("dbo", &request).unwrap();

        assert_eq!(
            create_sql,
            "CREATE TABLE [dbo].[users] (\n  [id] bigint IDENTITY(1,1) NOT NULL,\n  [name] nvarchar(255) NOT NULL DEFAULT N'guest',\n  CONSTRAINT [PK_users] PRIMARY KEY ([id])\n)"
        );
        assert_eq!(after_sqls.len(), 3);
        assert!(after_sqls[0].contains("@value = N'主键'"));
        assert!(after_sqls[1].contains("@value = N'用户名'"));
        assert!(after_sqls[2].contains("@value = N'用户表'"));
    }

    #[test]
    fn create_table_rejects_dangerous_default_fragments() {
        let request = CreateTableRequest {
            table_name: "users".to_string(),
            columns: vec![CreateTableColumnDef {
                name: "name".to_string(),
                column_type: "nvarchar(255)".to_string(),
                nullable: true,
                default_value: Some("x'; DROP TABLE dbo.users;--".to_string()),
                extra: "".to_string(),
                comment: "".to_string(),
            }],
            primary_keys: vec![],
            engine: "".to_string(),
            order_by: None,
            comment: "".to_string(),
        };

        assert!(build_create_table_sqls("dbo", &request).is_err());
    }

    #[test]
    fn create_table_rejects_non_whitelisted_sqlserver_column_types() {
        assert!(validate_sqlserver_column_type("nvarchar(255)").is_ok());
        assert!(validate_sqlserver_column_type("datetime2(7)").is_ok());
        assert!(validate_sqlserver_column_type("varbinary(max)").is_ok());
        assert!(
            validate_sqlserver_column_type("nvarchar(255) COLLATE Latin1_General_CI_AS").is_err()
        );
        assert!(validate_sqlserver_column_type("enum('a','b')").is_err());
        assert!(validate_sqlserver_column_type("decimal(39,2)").is_err());
    }

    #[test]
    fn table_sqls_use_sqlserver_syntax() {
        assert_eq!(
            build_drop_table_sql("dbo", "users"),
            "DROP TABLE [dbo].[users]"
        );
        assert_eq!(
            build_rename_table_sql("dbo", "old", "new"),
            "EXEC sp_rename N'[dbo].[old]', N'new'"
        );
        assert_eq!(
            build_truncate_table_sql("dbo", "logs"),
            "TRUNCATE TABLE [dbo].[logs]"
        );
        assert_eq!(
            build_clear_table_sql("dbo", "logs", true),
            "TRUNCATE TABLE [dbo].[logs]"
        );
        assert_eq!(
            build_clear_table_sql("dbo", "logs", false),
            "DELETE FROM [dbo].[logs]"
        );
    }

    #[test]
    fn rename_sqls_escape_quotes_in_qualified_names() {
        assert_eq!(
            build_rename_table_sql("d'bo", "o]l'd", "n]e'w"),
            "EXEC sp_rename N'[d''bo].[o]]l''d]', N'n]e''w'"
        );
        let current = col("na'me", "int", true, None, "", "");
        let request = AlterColumnRequest {
            old_name: "na'me".to_string(),
            new_name: "n]e'w".to_string(),
            column_type: "int".to_string(),
            nullable: true,
            default_value: None,
            extra: "".to_string(),
            comment: "".to_string(),
            is_primary: None,
            column_placement: None,
        };
        assert_eq!(
            build_alter_column_sqls("d'bo", "us]e'rs", &current, None, &request).unwrap(),
            ["EXEC sp_rename N'[d''bo].[us]]e''rs].[na''me]', N'n]e''w', N'COLUMN'"]
        );
    }

    #[test]
    fn column_sqls_support_add_alter_drop_and_reject_reordering() {
        let add = AddColumnRequest {
            name: "email".to_string(),
            column_type: "varchar(255)".to_string(),
            nullable: true,
            default_value: None,
            extra: "".to_string(),
            comment: "邮箱".to_string(),
            after_column: None,
        };
        let add_sqls = build_add_column_sqls("dbo", "users", &add).unwrap();
        assert_eq!(
            add_sqls[0],
            "ALTER TABLE [dbo].[users] ADD [email] varchar(255) NULL"
        );
        assert!(add_sqls[1].contains("@value = N'邮箱'"));

        let current = col("name", "nvarchar(100)", false, Some("guest"), "", "");
        let req = AlterColumnRequest {
            old_name: "name".to_string(),
            new_name: "display_name".to_string(),
            column_type: "nvarchar(200)".to_string(),
            nullable: true,
            default_value: None,
            extra: "".to_string(),
            comment: "显示名".to_string(),
            is_primary: None,
            column_placement: None,
        };
        let alter_sqls = build_alter_column_sqls("dbo", "users", &current, None, &req).unwrap();
        assert_eq!(
            alter_sqls[0],
            "EXEC sp_rename N'[dbo].[users].[name]', N'display_name', N'COLUMN'"
        );
        assert!(alter_sqls.contains(
            &"ALTER TABLE [dbo].[users] ALTER COLUMN [display_name] nvarchar(200) NULL".to_string()
        ));
        assert!(alter_sqls.iter().any(|sql| sql.contains("DROP CONSTRAINT")));
        assert!(alter_sqls
            .iter()
            .any(|sql| sql.contains("@value = N'显示名'")));

        let drop_column_sql = build_drop_column_sql("dbo", "users", "email");
        assert!(drop_column_sql.contains("DROP CONSTRAINT"));
        assert!(drop_column_sql.contains("ALTER TABLE [dbo].[users] DROP COLUMN [email]"));

        let mut reorder_req = req.clone();
        reorder_req.column_placement =
            Some(crate::db_ws::models::types::AlterColumnPlacement::First);
        assert!(build_alter_column_sqls("dbo", "users", &current, None, &reorder_req).is_err());

        let mut positioned_add = add;
        positioned_add.after_column = Some("name".to_string());
        assert!(build_add_column_sqls("dbo", "users", &positioned_add).is_err());

        let mut primary_req = req;
        primary_req.is_primary = Some(true);
        assert_eq!(
            build_alter_column_sqls("dbo", "users", &current, None, &primary_req)
                .expect_err("SQL Server should reject primary key changes in alter column"),
            "SQL Server 暂不支持通过修改列入口调整主键，请使用专门的索引/约束管理功能"
        );
    }

    #[test]
    fn generated_constraint_names_are_bounded_and_collision_resistant() {
        let plain_pk = primary_key_constraint_name("a_b");
        let escaped_pk = primary_key_constraint_name("a-b");
        assert_eq!(plain_pk, "PK_a_b");
        assert_ne!(plain_pk, escaped_pk);
        assert!(escaped_pk.starts_with("PK_a_b_"));

        let long_pk = primary_key_constraint_name(&"a".repeat(128));
        assert!(long_pk.chars().count() <= 128);
        assert_ne!(long_pk, primary_key_constraint_name(&"a".repeat(127)));

        let plain_default = default_constraint_name("a_b", "value");
        let escaped_default = default_constraint_name("a-b", "value");
        assert_ne!(plain_default, escaped_default);
        assert!(escaped_default.starts_with("DF_a_b_value_"));
        assert_ne!(
            default_constraint_name("a_b", "c"),
            default_constraint_name("a", "b_c")
        );
        assert!(
            default_constraint_name(&"t".repeat(128), &"c".repeat(128))
                .chars()
                .count()
                <= 128
        );
    }

    #[test]
    fn default_constraint_replacement_is_one_atomic_batch() {
        let current = col("value", "bigint", false, Some("1"), "", "");
        let request = AlterColumnRequest {
            old_name: "value".to_string(),
            new_name: "value".to_string(),
            column_type: "bigint".to_string(),
            nullable: false,
            default_value: Some("2".to_string()),
            extra: String::new(),
            comment: String::new(),
            is_primary: None,
            column_placement: None,
        };

        let sql = build_alter_column_sqls("dbo", "users", &current, None, &request)
            .expect("默认约束替换应可生成 SQL");
        assert_eq!(sql.len(), 1);
        assert!(sql[0].contains("SET XACT_ABORT ON"));
        assert!(sql[0].contains("BEGIN TRANSACTION"));
        assert!(sql[0].contains("DROP CONSTRAINT"));
        assert!(sql[0].contains("ADD CONSTRAINT"));
        assert!(sql[0].contains("COMMIT TRANSACTION"));
        assert!(sql[0].contains("ROLLBACK TRANSACTION"));
    }

    #[test]
    fn default_change_keeps_string_case_and_reuses_database_definitions() {
        let alter = |current: &str, requested: &str| {
            let current = col("value", "nvarchar(20)", false, Some(current), "", "");
            let request = AlterColumnRequest {
                old_name: "value".to_string(),
                new_name: "value".to_string(),
                column_type: "nvarchar(20)".to_string(),
                nullable: false,
                default_value: Some(requested.to_string()),
                extra: String::new(),
                comment: String::new(),
                is_primary: None,
                column_placement: None,
            };
            build_alter_column_sqls("dbo", "users", &current, None, &request).unwrap()
        };
        for (current, requested, expected) in [
            ("(N'A')", "(N'a')", "DEFAULT N'a' FOR"),
            ("(N'A')", "N'a'", "DEFAULT N'a' FOR"),
            ("(N'A')", "a", "DEFAULT N'a' FOR"),
            ("('A')", "('a')", "DEFAULT 'a' FOR"),
            ("(N'it''s A')", "(N'it''s a')", "DEFAULT N'it''s a' FOR"),
            ("(N'(X)')", "(N'(x)')", "DEFAULT N'(x)' FOR"),
            ("((1))", "((2))", "DEFAULT 2 FOR"),
            (
                "(getdate())",
                "(dateadd(day,1,getdate()))",
                "DEFAULT (dateadd(day,1,getdate())) FOR",
            ),
            (
                "(dateadd(day,(1),getdate()))",
                "((dateadd(day,(7),getdate())))",
                "DEFAULT (dateadd(day,(7),getdate())) FOR",
            ),
            ("(N'A')", "(N'a)'+N'b')", "DEFAULT (N'a)'+N'b') FOR"),
            ("((1))", "((1)+(2))", "DEFAULT ((1)+(2)) FOR"),
            ("(($0))", "(($0.5))", "DEFAULT ($0.5) FOR"),
            ("(0x00)", "(0x0F)", "DEFAULT (0x0F) FOR"),
            ("(N'A')", "([dbo].[f)]())", "DEFAULT ([dbo].[f)]()) FOR"),
            (
                "(N'A')",
                "(NEXT VALUE FOR [dbo].[seq])",
                "DEFAULT (NEXT VALUE FOR [dbo].[seq]) FOR",
            ),
            ("(N'A')", "(system_user)", "DEFAULT (system_user) FOR"),
            // 没有外层括号或括号内只有单词的内容仍按普通文本处理。
            ("(N'A')", "(a)", "DEFAULT N'(a)' FOR"),
            ("(N'A')", "(24 hours)", "DEFAULT N'(24 hours)' FOR"),
            ("(N'A')", "(it's)", "DEFAULT N'(it''s)' FOR"),
            ("(N'A')", "(a) or (b)", "DEFAULT N'(a) or (b)' FOR"),
            ("(N'A')", "other(none)", "DEFAULT N'other(none)' FOR"),
            ("(N'A')", "'(f(x))'", "DEFAULT '(f(x))' FOR"),
            ("(N'A')", "inf", "DEFAULT N'inf' FOR"),
            ("(N'A')", "nan", "DEFAULT N'nan' FOR"),
            ("(N'A')", "infinity", "DEFAULT N'infinity' FOR"),
            ("(N'A')", "-inf", "DEFAULT N'-inf' FOR"),
            ("(N'A')", "+Infinity", "DEFAULT N'+Infinity' FOR"),
            ("(N'A')", "NaN", "DEFAULT N'NaN' FOR"),
            ("(N'A')", "1.5", "DEFAULT 1.5 FOR"),
            ("(N'A')", "-3", "DEFAULT -3 FOR"),
            ("(N'A')", "+5", "DEFAULT +5 FOR"),
            ("(N'A')", "1e5", "DEFAULT 1e5 FOR"),
            ("(N'A')", ".5", "DEFAULT .5 FOR"),
            ("(N'A')", "'a' 'b'", "DEFAULT N'''a'' ''b''' FOR"),
        ] {
            let sqls = alter(current, requested);
            assert_eq!(sqls.len(), 1, "{current} -> {requested}: {sqls:?}");
            assert!(sqls[0].contains(expected), "{requested}: {sqls:?}");
        }
        for (current, requested) in [
            ("(N'A')", "N'A'"),
            ("(getdate())", "GETDATE()"),
            ("(NULL)", "null"),
            ("(left(N'A',(1)))", "LEFT(N'A',(1))"),
            (
                "(dateadd(day,(1),getdate()))",
                "(dateadd(day,(1),getdate()))",
            ),
        ] {
            assert!(alter(current, requested).is_empty(), "{requested}");
        }
    }

    #[test]
    fn altered_character_columns_keep_their_collation() {
        let alter = |new_name: &str, to: &str, nullable: bool, default: Option<&str>| {
            let current = col("code", "varchar(20)", false, default, "", "");
            let request = AlterColumnRequest {
                old_name: "code".to_string(),
                new_name: new_name.to_string(),
                column_type: to.to_string(),
                nullable,
                default_value: default.map(str::to_string),
                extra: String::new(),
                comment: String::new(),
                is_primary: None,
                column_placement: None,
            };
            let collation = Some("Latin1_General_BIN2");
            build_alter_column_sqls("dbo", "users", &current, collation, &request).unwrap()
        };
        let prefix = "ALTER TABLE [dbo].[users] ALTER COLUMN";
        for (to, nullable, expected) in [
            (
                "varchar(40)",
                false,
                "varchar(40) COLLATE Latin1_General_BIN2 NOT NULL",
            ),
            (
                "varchar(20)",
                true,
                "varchar(20) COLLATE Latin1_General_BIN2 NULL",
            ),
            (
                "NCHAR (5)",
                false,
                "NCHAR (5) COLLATE Latin1_General_BIN2 NOT NULL",
            ),
            (
                "nvarchar(max)",
                false,
                "nvarchar(max) COLLATE Latin1_General_BIN2 NOT NULL",
            ),
            ("int", false, "int NOT NULL"),
            ("varbinary(20)", false, "varbinary(20) NOT NULL"),
            ("xml", false, "xml NOT NULL"),
        ] {
            assert_eq!(
                alter("code", to, nullable, None),
                [format!("{prefix} [code] {expected}")]
            );
        }

        let renamed = alter("name", "varchar(40)", false, None);
        assert_eq!(renamed.len(), 2, "{renamed:?}");
        assert_eq!(
            renamed[1],
            format!("{prefix} [name] varchar(40) COLLATE Latin1_General_BIN2 NOT NULL")
        );

        let rebuilt = alter("code", "nvarchar(20)", false, Some("('a')"));
        assert_eq!(rebuilt.len(), 1, "{rebuilt:?}");
        assert!(rebuilt[0].contains("EXEC(@addDefault_"), "{rebuilt:?}");
        assert!(
            rebuilt[0].contains(&format!(
                "{prefix} [code] nvarchar(20) COLLATE Latin1_General_BIN2 NOT NULL;"
            )),
            "{rebuilt:?}"
        );

        assert!(alter("code", "varchar(20)", false, None).is_empty());
        assert_eq!(alter("name", "varchar(20)", false, None).len(), 1);
    }

    #[test]
    fn default_constraint_is_rebuilt_only_when_the_type_change_requires_it() {
        let alter = |from: &str, to: &str, default: Option<&str>, name: Option<&str>| {
            let current = col("value", from, true, Some("((1))"), "", "");
            let request = AlterColumnRequest {
                old_name: "value".to_string(),
                new_name: "value".to_string(),
                column_type: to.to_string(),
                nullable: false,
                default_value: default.map(str::to_string),
                extra: String::new(),
                comment: String::new(),
                is_primary: None,
                column_placement: None,
            };
            build_alter_column_sqls_with_default_constraint_name(
                "dbo",
                "users",
                &current,
                None,
                &request,
                name.map_or(
                    DefaultConstraintName::Unspecified,
                    DefaultConstraintName::Named,
                ),
            )
            .unwrap()
        };
        let unchanged = Some("((1))");
        for (from, to) in [
            ("int", "int"),
            ("int", "INT"),
            ("varchar(10)", "varchar(20)"),
            ("nvarchar(max)", "nvarchar(MAX)"),
            ("decimal(10,2)", "decimal(12,4)"),
            ("datetime2(3)", "datetime2(7)"),
            ("real", "float(24)"),
        ] {
            assert_eq!(
                alter(from, to, unchanged, None),
                [format!(
                    "ALTER TABLE [dbo].[users] ALTER COLUMN [value] {to} NOT NULL"
                )]
            );
        }
        for (from, to) in [
            ("int", "bigint"),
            ("varchar(10)", "nvarchar(10)"),
            ("varchar(10)", "varchar(max)"),
            ("varbinary(max)", "varbinary(10)"),
            ("decimal(10,2)", "numeric(10,2)"),
            ("float(53)", "float(24)"),
            ("phone", "varchar(20)"),
        ] {
            let sqls = alter(from, to, unchanged, None);
            assert_eq!(sqls.len(), 1, "{sqls:?}");
            let positions = [
                "BEGIN TRANSACTION",
                "dc.definition",
                "DROP CONSTRAINT",
                &format!("ALTER COLUMN [value] {to} NOT NULL"),
                "EXEC(@addDefault_",
                "COMMIT TRANSACTION",
            ]
            .map(|part| {
                sqls[0]
                    .find(part)
                    .unwrap_or_else(|| panic!("{part}: {sqls:?}"))
            });
            assert!(positions.is_sorted(), "{sqls:?}");
        }

        // 默认值同时变化时按新值重建；清除默认值时不再重建。
        let changed = alter("int", "varchar(20)", Some("a'b"), Some("df]x"));
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(changed[0].contains("N'CONSTRAINT [df]]x] '"), "{changed:?}");
        assert!(changed[0].contains("N'N''a''''b'''"), "{changed:?}");
        let cleared = alter("int", "bigint", None, None);
        assert_eq!(cleared.len(), 1, "{cleared:?}");
        assert!(cleared[0].contains("DROP CONSTRAINT"));
        assert!(!cleared[0].contains("@addDefault_"), "{cleared:?}");
    }

    #[test]
    fn drop_default_constraint_executes_a_prepared_statement_variable() {
        let sql = build_drop_default_constraint_sql("d'bo", "users", "email");
        let (declaration, _) = sql.split_once(" nvarchar(max);").unwrap();
        let variable = declaration.strip_prefix("DECLARE ").unwrap();
        assert!(sql.contains(&format!(
            "SELECT {variable} = N'ALTER TABLE [d''bo].[users] DROP CONSTRAINT ' + QUOTENAME(dc.name)"
        )));
        assert!(sql.ends_with(&format!("IF {variable} IS NOT NULL EXEC({variable});")));
        // 同一批次可能包含多列，变量不能重名。
        assert!(!build_drop_default_constraint_sql("d'bo", "users", "name").contains(variable));
    }

    #[test]
    fn drop_column_rolls_back_default_constraint_drop_when_column_drop_fails() {
        let sql = build_drop_column_sql("dbo", "users", "email");
        let begin = sql.find("BEGIN TRANSACTION").expect("事务开始");
        let drop_default = sql.find("DROP CONSTRAINT").expect("删除默认约束");
        let drop_column = sql.find("DROP COLUMN").expect("删除字段");
        let commit = sql.find("COMMIT TRANSACTION").expect("提交事务");
        assert!(begin < drop_default && drop_default < drop_column && drop_column < commit);
        assert!(sql.contains("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION"));
        assert!(sql.contains("THROW;"));
    }
}
