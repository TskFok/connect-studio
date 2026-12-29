//! 用模拟 TDS 服务端验证多语句 DDL 的事务边界，请求经过真实的 tiberius 客户端和 bb8 连接池。
//! 服务端只模拟 `@@TRANCOUNT` 与提交/回滚，不解析 T-SQL；真实行为由末尾默认忽略的测试验证，
//! 须串行运行，否则查询系统目录时可能与其他测试的 DDL 死锁：
//! DB_CONNECT_TEST_SQLSERVER_URL=sqlserver://user:password@host:port/db cargo test --lib sqlserver_live_ddl -- --ignored --test-threads=1
use super::*;
use crate::db_ws::db::schema_sync::sqlserver::build_atomic_sqlserver_batch;
use crate::db_ws::db::sqlserver::SqlServerConnectionManager;
use crate::db_ws::db::sqlserver_objects::create_index;
use crate::db_ws::models::types::{CreateIndexColumn, CreateIndexRequest, CreateTableColumnDef};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const ROLLBACK: &str = "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION";

#[derive(Default)]
struct ServerState {
    /// 已提交的语句，即 DDL 失败后仍会留在数据库里的结果。
    committed: Vec<String>,
    /// 收到的全部批次，不含连接池的 `SELECT 1` 探活。
    received: Vec<String>,
    connections: usize,
    /// 含有该片段的批次报错。
    reject: Option<&'static str>,
    /// 收到含有该片段的批次后直接断开连接。
    disconnect: Option<&'static str>,
    /// 收到含有该片段的批次后不再响应。
    hang: Option<&'static str>,
}

type SharedState = Arc<Mutex<ServerState>>;

enum Reply {
    Done,
    Error(&'static str),
    Disconnect,
    Hang,
}

/// 单个会话的事务状态；会话断开时未提交的语句随之丢弃。
#[derive(Default)]
struct Session {
    trancount: u32,
    pending: Vec<String>,
}

impl Session {
    fn rollback(&mut self) {
        self.trancount = 0;
        self.pending.clear();
    }

    fn execute(&mut self, sql: String, state: &mut ServerState) -> Reply {
        if sql == "SELECT 1" {
            return Reply::Done;
        }
        state.received.push(sql.clone());
        let matches = |marker: Option<&str>| marker.is_some_and(|marker| sql.contains(marker));
        if matches(state.disconnect) {
            return Reply::Disconnect;
        }
        if matches(state.hang) {
            return Reply::Hang;
        }
        if matches(state.reject) {
            // 自带 TRY/CATCH 的批次会先回滚全部事务（含外层）再 THROW。
            if sql.contains("BEGIN CATCH") {
                self.rollback();
            }
            return Reply::Error("rejected");
        }
        match sql.as_str() {
            "BEGIN TRANSACTION" => self.trancount += 1,
            "COMMIT TRANSACTION" if self.trancount == 0 => {
                return Reply::Error("no corresponding BEGIN TRANSACTION")
            }
            "COMMIT TRANSACTION" => {
                self.trancount -= 1;
                if self.trancount == 0 {
                    state.committed.append(&mut self.pending);
                }
            }
            ROLLBACK => self.rollback(),
            _ if sql.starts_with("SELECT") => {}
            _ if self.trancount > 0 => self.pending.push(sql),
            _ => state.committed.push(sql),
        }
        Reply::Done
    }
}

/// 读取一条完整的 TDS 消息，返回消息类型与内容；对端断开时返回 `None`。
async fn read_message(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut payload = Vec::new();
    loop {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).await.ok()?;
        let length = u16::from_be_bytes([header[2], header[3]]) as usize - header.len();
        let start = payload.len();
        payload.resize(start + length, 0);
        stream.read_exact(&mut payload[start..]).await.ok()?;
        if header[1] & 1 == 1 {
            return Some((header[0], payload));
        }
    }
}

async fn write_message(stream: &mut TcpStream, payload: &[u8]) {
    let mut message = vec![4, 1];
    message.extend(((payload.len() + 8) as u16).to_be_bytes());
    message.extend([0; 4]);
    message.extend(payload);
    // 客户端可能已经断开，由下一次读取结束会话。
    let _ = stream.write_all(&message).await;
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn done_token(error: bool) -> Vec<u8> {
    let mut token = vec![0xfd, u8::from(error) << 1];
    token.extend([0; 11]);
    token
}

fn error_response(message: &str) -> Vec<u8> {
    let mut body = 50000u32.to_le_bytes().to_vec();
    body.extend([1, 16]);
    body.extend((message.len() as u16).to_le_bytes());
    body.extend(utf16(message));
    body.extend([0; 6]); // 空的服务器名、过程名，以及行号。
    let mut response = vec![0xaa];
    response.extend((body.len() as u16).to_le_bytes());
    response.extend(body);
    response.extend(done_token(true));
    response
}

async fn serve(mut stream: TcpStream, state: SharedState) {
    let mut session = Session::default();
    while let Some((kind, payload)) = read_message(&mut stream).await {
        let response = match kind {
            // PRELOGIN：版本，以及“不支持加密”。
            0x12 => vec![0, 0, 11, 0, 6, 1, 0, 17, 0, 1, 0xff, 16, 0, 0, 0, 0, 0, 2],
            // LOGIN7：LOGINACK（TDS 7.4，空程序名）。
            0x10 => {
                let mut ack = vec![0xad, 10, 0, 1, 0x74, 0, 0, 4, 0, 16, 0, 0, 0];
                ack.extend(done_token(false));
                ack
            }
            // SQLBatch：22 字节 ALL_HEADERS 之后是 UTF-16 文本。
            0x01 => {
                let units: Vec<u16> = payload[22..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|unit| u16::from_le_bytes(*unit))
                    .collect();
                let sql = String::from_utf16(&units).unwrap();
                let reply = session.execute(sql, &mut state.lock().unwrap());
                match reply {
                    Reply::Done => done_token(false),
                    Reply::Error(message) => error_response(message),
                    Reply::Disconnect => return,
                    Reply::Hang => continue,
                }
            }
            kind => panic!("未模拟的 TDS 消息类型 {kind}"),
        };
        write_message(&mut stream, &response).await;
    }
}

/// 连接池只有一个连接：未结束的事务若被还回，后续操作必然受影响。
async fn server(configure: impl FnOnce(&mut ServerState)) -> (SqlServerPool, SharedState) {
    let mut state = ServerState::default();
    configure(&mut state);
    let state = Arc::new(Mutex::new(state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = tiberius::Config::new();
    config.host("127.0.0.1");
    config.port(listener.local_addr().unwrap().port());
    config.authentication(tiberius::AuthMethod::sql_server("u", "p"));
    config.encryption(tiberius::EncryptionLevel::NotSupported);
    let shared = state.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            shared.lock().unwrap().connections += 1;
            tokio::spawn(serve(stream, shared.clone()));
        }
    });
    let pool = bb8::Pool::builder()
        .max_size(1)
        .connection_timeout(Duration::from_secs(5))
        .build_unchecked(SqlServerConnectionManager::new(config));
    (pool, state)
}

fn add_request() -> AddColumnRequest {
    AddColumnRequest {
        name: "code".into(),
        column_type: "int".into(),
        nullable: true,
        default_value: None,
        extra: String::new(),
        comment: "note".into(),
        after_column: None,
    }
}

fn create_request() -> CreateTableRequest {
    CreateTableRequest {
        table_name: "items".into(),
        columns: vec![CreateTableColumnDef {
            name: "id".into(),
            column_type: "int".into(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: "note".into(),
        }],
        primary_keys: vec![],
        engine: String::new(),
        order_by: None,
        comment: String::new(),
    }
}

/// 依次改名、替换默认值（批次自带事务）、更新注释。
fn alter_sqls() -> Vec<String> {
    let current = ColumnInfo {
        name: "code".into(),
        column_type: "int".into(),
        nullable: true,
        key: String::new(),
        default_value: None,
        extra: String::new(),
        comment: String::new(),
    };
    let request = AlterColumnRequest {
        old_name: "code".into(),
        new_name: "renamed".into(),
        column_type: "int".into(),
        nullable: true,
        default_value: Some("1".into()),
        extra: String::new(),
        comment: "note".into(),
        is_primary: None,
        column_placement: None,
    };
    let sqls = build_alter_column_sqls("dbo", "items", &current, None, &request).unwrap();
    assert_eq!(sqls.len(), 3, "{sqls:?}");
    assert!(sqls[1].contains("BEGIN CATCH"), "{sqls:?}");
    sqls
}

/// 失败后不能留下部分结果；同一连接应可立即执行后续 DDL 并真正提交。
async fn assert_rolled_back(
    pool: &SqlServerPool,
    state: &SharedState,
    result: Result<(), String>,
    action: &str,
) {
    let error = result.unwrap_err();
    let prefix = format!("SQL Server {action}: ");
    assert!(error.starts_with(&prefix), "{error}");
    assert!(error.contains("rejected"), "{error}");
    let reject = {
        let mut state = state.lock().unwrap();
        assert_eq!(state.committed, Vec::<String>::new(), "{action}");
        state.reject.take()
    };
    add_column(pool, "dbo", "items", &add_request())
        .await
        .unwrap();
    let mut state = state.lock().unwrap();
    assert_eq!(state.committed.len(), 2, "{:?}", state.committed);
    assert_eq!(state.connections, 1, "正常回滚后应复用连接");
    state.committed.clear();
    state.reject = reject;
}

#[tokio::test]
async fn failed_later_statement_rolls_back_earlier_statements() {
    let (pool, state) = server(|state| state.reject = Some("sp_addextendedproperty")).await;
    let result = create_table(&pool, "dbo", &create_request()).await;
    assert_rolled_back(&pool, &state, result, "新建表失败").await;
    let result = add_column(&pool, "dbo", "items", &add_request()).await;
    assert_rolled_back(&pool, &state, result, "新增列失败").await;
    let result = run_sqls(&pool, "修改列失败", &alter_sqls()).await;
    assert_rolled_back(&pool, &state, result, "修改列失败").await;
    let index = CreateIndexRequest {
        index_name: "idx".into(),
        index_type: "INDEX".into(),
        index_method: None,
        columns: vec![CreateIndexColumn {
            column_name: "id".into(),
            length: None,
            order: None,
        }],
        comment: Some("note".into()),
    };
    let result = create_index(&pool, "dbo", "items", &index).await;
    assert_rolled_back(&pool, &state, result, "创建索引失败").await;

    let (pool, state) = server(|state| state.reject = Some("DROP SCHEMA")).await;
    let result = rename_schema(&pool, "old", "new").await;
    assert_rolled_back(&pool, &state, result, "重命名 schema 失败").await;
}

/// 自带事务的批次失败时已回滚外层事务，外层收尾不能掩盖原始错误。
#[tokio::test]
async fn nested_batch_rollback_keeps_original_error() {
    let (pool, state) = server(|state| state.reject = Some("BEGIN CATCH")).await;
    let result = run_sqls(&pool, "修改列失败", &alter_sqls()).await;
    assert_rolled_back(&pool, &state, result, "修改列失败").await;
}

#[tokio::test]
async fn unfinished_transactions_never_return_to_the_pool() {
    type Configure = fn(&mut ServerState);
    let cases: [(&str, Configure); 4] = [
        ("提交时断开", |state| state.disconnect = Some("COMMIT")),
        ("提交被拒绝", |state| state.reject = Some("COMMIT")),
        ("回滚失败", |state| {
            state.reject = Some("sp_addextendedproperty");
            state.disconnect = Some(ROLLBACK);
        }),
        ("执行被取消", |state| {
            state.hang = Some("sp_addextendedproperty")
        }),
    ];
    for (case, configure) in cases {
        let (pool, state) = server(configure).await;
        let request = add_request();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            add_column(&pool, "dbo", "items", &request),
        )
        .await;
        match result {
            Ok(result) => {
                let error = result.unwrap_err();
                assert!(error.starts_with("SQL Server 新增列失败: "), "{error}");
                // 回滚失败时仍返回语句本身的错误。
                assert!(
                    case == "提交时断开" || error.contains("rejected"),
                    "{error}"
                );
            }
            Err(_) => assert_eq!(case, "执行被取消"),
        }
        {
            let mut state = state.lock().unwrap();
            assert_eq!(state.committed, Vec::<String>::new(), "{case}");
            (state.reject, state.disconnect, state.hang) = (None, None, None);
        }
        add_column(&pool, "dbo", "items", &request).await.unwrap();
        let state = state.lock().unwrap();
        assert_eq!(state.committed.len(), 2, "{case}");
        assert_eq!(state.connections, 2, "{case}：应改用新连接");
    }
}

/// 单条语句本身就是原子的，保持自动提交：内存优化表等 DDL 不允许出现在用户事务中。
#[tokio::test]
async fn single_statements_are_sent_without_a_transaction() {
    let (pool, state) = server(|_| {}).await;
    drop_table(&pool, "dbo", "items").await.unwrap();
    drop_column(&pool, "dbo", "items", "code").await.unwrap();
    assert_eq!(
        state.lock().unwrap().received,
        [
            build_drop_table_sql("dbo", "items"),
            build_drop_column_sql("dbo", "items", "code"),
        ]
    );
}

async fn execute(pool: &SqlServerPool, sql: &str) {
    execute_batch(&mut pool.get().await.unwrap(), sql)
        .await
        .unwrap();
}

/// 名称以 `prefix` 开头的 schema 及其对象、列、默认值和注释，只包含已提交的结果。
async fn snapshot(pool: &SqlServerPool, prefix: &str) -> Vec<String> {
    let mut client = pool.get().await.unwrap();
    let rows = client
        .simple_query(format!(
            "SELECT s.name + N'|' + ISNULL(o.name, N'') + N'|' + ISNULL(c.name, N'') + N'|' \
                    + ISNULL(TYPE_NAME(c.user_type_id), N'') + N'|' \
                    + ISNULL(d.definition, N'') + N'|' \
                    + ISNULL(CAST(p.value AS nvarchar(100)), N'') AS item \
             FROM sys.schemas s \
             LEFT JOIN sys.objects o ON o.schema_id = s.schema_id AND o.type <> 'D' \
             LEFT JOIN sys.columns c ON c.object_id = o.object_id \
             LEFT JOIN sys.default_constraints d \
                    ON d.parent_object_id = c.object_id AND d.parent_column_id = c.column_id \
             LEFT JOIN sys.extended_properties p \
                    ON p.class = 1 AND p.major_id = o.object_id AND p.minor_id = c.column_id \
             WHERE LEFT(s.name, LEN({0})) = {0} ORDER BY 1",
            n_str(prefix)
        ))
        .await
        .unwrap()
        .into_first_result()
        .await
        .unwrap();
    rows.iter()
        .map(|row| row.get::<&str, _>("item").unwrap().to_string())
        .collect()
}

/// 各含一个连接的两个连接池：分别用于执行 DDL 和观察已提交的结果。
fn live_pools() -> [SqlServerPool; 2] {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").expect("isolated SQL Server URL");
    let url = reqwest::Url::parse(&url).unwrap();
    let config = serde_json::from_value(serde_json::json!({
        "database_type": "sqlserver",
        "name": "t",
        "host": url.host_str().unwrap(),
        "port": url.port().unwrap(),
        "username": url.username(),
        "password": url.password().unwrap(),
        "database": url.path().trim_start_matches('/'),
        "ssl_mode": "required_insecure",
    }))
    .unwrap();
    let tds = crate::db_ws::db::sqlserver::build_tiberius_config(
        url.host_str().unwrap(),
        url.port().unwrap(),
        &config,
    )
    .unwrap();
    [(); 2].map(|()| {
        bb8::Pool::builder()
            .max_size(1)
            .build_unchecked(SqlServerConnectionManager::new(tds.clone()))
    })
}

/// 各操作在真实 SQL Server 上中途失败或被取消时不留下部分结果，同一连接池随后可以重试成功。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_rolls_back_when_later_statement_fails() {
    let [pool, observer] = live_pools();
    // 默认值约束与现有表重名，让自带事务的批次失败；
    // 被架构绑定视图引用的表不能转移，让重命名在已转移该视图之后失败。
    let taken = default_constraint_name("nested", "renamed");
    for sql in [
        "CREATE SCHEMA ddl_tx",
        "CREATE SCHEMA ddl_tx_old",
        "CREATE TABLE ddl_tx.added (id int)",
        "CREATE TABLE ddl_tx.altered (code int)",
        "CREATE TABLE ddl_tx.nested (code int)",
        "CREATE TABLE ddl_tx.cancelled (id int)",
        &format!("CREATE TABLE ddl_tx.{taken} (id int)"),
        "CREATE TABLE ddl_tx_old.items (id int)",
        "CREATE VIEW ddl_tx_old.bound WITH SCHEMABINDING AS SELECT id FROM ddl_tx_old.items",
    ] {
        execute(&observer, sql).await;
    }

    // 扩展属性的值上限为 7500 字节。
    let too_long = "x".repeat(4000);
    let mut create = create_request();
    create.columns[0].comment = too_long.clone();
    let mut add = add_request();
    add.comment = too_long.clone();
    let mut alter = AlterColumnRequest {
        old_name: "code".into(),
        new_name: "renamed".into(),
        column_type: "bigint".into(),
        nullable: true,
        default_value: Some("1".into()),
        extra: String::new(),
        comment: too_long,
        is_primary: None,
        column_placement: None,
    };

    let mut partial = Vec::new();
    let mut before = snapshot(&observer, "ddl_tx").await;
    let failures: [(
        &str,
        &str,
        futures_util::future::BoxFuture<Result<(), String>>,
    ); 5] = [
        (
            "新建表失败",
            "15097",
            Box::pin(create_table(&pool, "ddl_tx", &create)),
        ),
        (
            "新增列失败",
            "15097",
            Box::pin(add_column(&pool, "ddl_tx", "added", &add)),
        ),
        (
            "修改列失败",
            "15097",
            Box::pin(alter_column(&pool, "ddl_tx", "altered", &alter)),
        ),
        (
            "修改列失败",
            "2714",
            Box::pin(alter_column(&pool, "ddl_tx", "nested", &alter)),
        ),
        (
            "重命名 schema 失败",
            "15348",
            Box::pin(rename_schema(&pool, "ddl_tx_old", "ddl_tx_new")),
        ),
    ];
    for (action, code, operation) in failures {
        let error = operation.await.unwrap_err();
        assert!(
            error.starts_with(&format!("SQL Server {action}: "))
                && error.contains(&format!("code: {code},")),
            "{action} {code}: {error}"
        );
        let after = snapshot(&observer, "ddl_tx").await;
        if after != before {
            partial.push((action, code));
            before = after;
        }
    }

    // 第一条语句等待表锁时取消执行；锁释放后不能留下已新增的列。
    add.comment = "note".into();
    let mut lock = observer.get().await.unwrap();
    for sql in [
        "BEGIN TRANSACTION",
        "SELECT * FROM ddl_tx.cancelled WITH (TABLOCKX, HOLDLOCK)",
    ] {
        execute_batch(&mut lock, sql).await.unwrap();
    }
    let cancelled = tokio::time::timeout(
        Duration::from_secs(2),
        add_column(&pool, "ddl_tx", "cancelled", &add),
    )
    .await;
    assert!(cancelled.is_err());
    execute_batch(&mut lock, "ROLLBACK TRANSACTION")
        .await
        .unwrap();
    drop(lock);
    if let Err(error) = add_column(&pool, "ddl_tx", "cancelled", &add).await {
        assert!(error.contains("code: 2705,"), "{error}");
        partial.push(("取消后重试", "2705"));
    }
    assert_eq!(partial, [], "失败后残留了部分结果");

    // 排除失败原因后，同样的操作可以直接重试并真正提交。
    create.columns[0].comment = "note".into();
    alter.comment = "note".into();
    execute(&observer, &format!("DROP TABLE ddl_tx.{taken}")).await;
    execute(&observer, "DROP VIEW ddl_tx_old.bound").await;
    create_table(&pool, "ddl_tx", &create).await.unwrap();
    add_column(&pool, "ddl_tx", "added", &add).await.unwrap();
    for table in ["altered", "nested"] {
        alter_column(&pool, "ddl_tx", table, &alter).await.unwrap();
    }
    rename_schema(&pool, "ddl_tx_old", "ddl_tx_new")
        .await
        .unwrap();
    assert_eq!(
        snapshot(&observer, "ddl_tx").await,
        [
            "ddl_tx_new|items|id|int||",
            "ddl_tx|added|code|int||note",
            "ddl_tx|added|id|int||",
            "ddl_tx|altered|renamed|bigint|((1))|note",
            "ddl_tx|cancelled|code|int||note",
            "ddl_tx|cancelled|id|int||",
            "ddl_tx|items|id|int||note",
            "ddl_tx|nested|renamed|bigint|((1))|note",
        ]
    );
    for table in ["added", "altered", "cancelled", "items", "nested"] {
        drop_table(&pool, "ddl_tx", table).await.unwrap();
    }
    drop_table(&pool, "ddl_tx_new", "items").await.unwrap();
    drop_schema(&pool, "ddl_tx").await.unwrap();
    drop_schema(&pool, "ddl_tx_new").await.unwrap();
}

/// 设置、替换、清除默认值和删除列在真实 SQL Server 上可用，标识符含特殊字符时同样如此。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_replaces_defaults_and_drops_columns() {
    let [pool, observer] = live_pools();
    let (schema, table) = ("ddl_default'x", "it]e'ms");
    execute(&observer, &build_create_schema_sql(schema)).await;
    // a、b 的默认值约束由系统命名，c 没有默认值。
    let create = format!(
        "CREATE TABLE {}.{} (id int, a int DEFAULT 1, b int DEFAULT 1, c int)",
        sqlserver_id(schema),
        sqlserver_id(table)
    );
    execute(&observer, &create).await;
    let columns = |items: &[&str]| -> Vec<String> {
        items
            .iter()
            .map(|item| format!("{schema}|{table}|{item}|"))
            .collect()
    };
    let alter = |column: &str, default: Option<&str>| AlterColumnRequest {
        old_name: column.into(),
        new_name: column.into(),
        column_type: "int".into(),
        nullable: true,
        default_value: default.map(str::to_string),
        extra: String::new(),
        comment: String::new(),
        is_primary: None,
        column_placement: None,
    };
    for (column, default) in [("a", Some("2")), ("b", None), ("c", Some("3"))] {
        alter_column(&pool, schema, table, &alter(column, default))
            .await
            .unwrap();
    }
    assert_eq!(
        snapshot(&observer, "ddl_default").await,
        columns(&["a|int|((2))", "b|int|", "c|int|((3))", "id|int|"])
    );

    // 结构同步替换主键时，会把多列的默认值变更放进同一批次。
    let combined = ["a", "c"]
        .map(|column| build_replace_default_constraint_sql(schema, table, column, None))
        .join(";\n");
    execute(&pool, &combined).await;
    assert_eq!(
        snapshot(&observer, "ddl_default").await,
        columns(&["a|int|", "b|int|", "c|int|", "id|int|"])
    );

    // 分别删除有默认值和没有默认值的列。
    alter_column(&pool, schema, table, &alter("a", Some("4")))
        .await
        .unwrap();
    for column in ["a", "b", "c"] {
        drop_column(&pool, schema, table, column).await.unwrap();
    }
    assert_eq!(
        snapshot(&observer, "ddl_default").await,
        columns(&["id|int|"])
    );
    drop_table(&pool, schema, table).await.unwrap();
    drop_schema(&pool, schema).await.unwrap();
}

/// 表中各默认值约束的列名、约束名（系统命名的记为 `system`）和定义。
async fn default_constraints(pool: &SqlServerPool, schema: &str, table: &str) -> Vec<String> {
    let mut client = pool.get().await.unwrap();
    let rows = client
        .simple_query(format!(
            "SELECT c.name + N'|' + CASE d.is_system_named WHEN 1 THEN N'system' ELSE d.name END \
                    + N'|' + d.definition AS item \
             FROM sys.default_constraints d \
             JOIN sys.columns c \
               ON c.object_id = d.parent_object_id AND c.column_id = d.parent_column_id \
             JOIN sys.tables t ON t.object_id = d.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             WHERE s.name = {} AND t.name = {} ORDER BY 1",
            n_str(schema),
            n_str(table)
        ))
        .await
        .unwrap()
        .into_first_result()
        .await
        .unwrap();
    rows.iter()
        .map(|row| row.get::<&str, _>("item").unwrap().to_string())
        .collect()
}

/// 修改带默认值列的类型时，默认值及用户指定的约束名保持不变，失败时约束也不丢失。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_changes_types_of_columns_with_defaults() {
    let [pool, observer] = live_pools();
    let (schema, table) = ("ddl_type]x", "it]ems");
    execute(&observer, &build_create_schema_sql(schema)).await;
    let target = format!("{}.{}", sqlserver_id(schema), sqlserver_id(table));
    execute(
        &observer,
        &format!(
            "CREATE TABLE {target} (\
               changed int CONSTRAINT df_changed DEFAULT 1, \
               cleared int CONSTRAINT df_cleared DEFAULT 1, \
               expression nvarchar(10) DEFAULT (upper('x') + '''y'), \
               longer varchar(10) CONSTRAINT df_longer DEFAULT 'a', \
               named int NOT NULL CONSTRAINT [df]]na'med] DEFAULT 300, \
               [pre'cise] real DEFAULT 1)"
        ),
    )
    .await;
    execute(&observer, &format!("INSERT INTO {target} DEFAULT VALUES")).await;
    let columns = crate::db_ws::db::sqlserver::get_table_structure(&observer, schema, table)
        .await
        .unwrap();
    // 与界面一致：未编辑的字段原样提交数据库返回的定义。
    let alter = |column: &str, column_type: &str| {
        let current = columns.iter().find(|item| item.name == column).unwrap();
        AlterColumnRequest {
            old_name: column.into(),
            new_name: column.into(),
            column_type: column_type.into(),
            nullable: current.nullable,
            default_value: current.default_value.clone(),
            extra: String::new(),
            comment: String::new(),
            is_primary: None,
            column_placement: None,
        }
    };

    // 分别在改类型时（已有值 300 超出 tinyint）和其后更新注释时失败。
    let before = (
        snapshot(&observer, schema).await,
        default_constraints(&observer, schema, table).await,
    );
    let overflow = alter("named", "tinyint");
    let mut commented = alter("named", "bigint");
    commented.new_name = "renamed".into();
    commented.comment = "x".repeat(4000);
    for (request, code) in [(&overflow, "220"), (&commented, "15097")] {
        let error = alter_column(&pool, schema, table, request)
            .await
            .unwrap_err();
        assert!(error.contains(&format!("code: {code},")), "{error}");
        let after = (
            snapshot(&observer, schema).await,
            default_constraints(&observer, schema, table).await,
        );
        assert_eq!(after, before, "{code}");
    }

    let mut changed = alter("changed", "bigint");
    changed.default_value = Some("2".into());
    let mut cleared = alter("cleared", "bigint");
    cleared.default_value = None;
    commented.comment = "note".into();
    for request in [
        changed,
        cleared,
        alter("expression", "nvarchar(max)"),
        alter("longer", "varchar(20)"),
        commented,
        alter("pre'cise", "float(53)"),
    ] {
        alter_column(&pool, schema, table, &request)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", request.old_name));
    }
    assert_eq!(
        default_constraints(&observer, schema, table).await,
        [
            "changed|df_changed|((2))",
            "expression|system|(upper('x')+'''y')",
            "longer|df_longer|('a')",
            "pre'cise|system|((1))",
            "renamed|df]na'med|((300))",
        ]
    );
    assert_eq!(
        snapshot(&observer, schema).await,
        [
            "changed|bigint|((2))|",
            "cleared|bigint||",
            "expression|nvarchar|(upper('x')+'''y')|",
            "longer|varchar|('a')|",
            "pre'cise|float|((1))|",
            "renamed|bigint|((300))|note",
        ]
        .map(|item| format!("{schema}|{table}|{item}"))
    );
    drop_table(&pool, schema, table).await.unwrap();
    drop_schema(&pool, schema).await.unwrap();
}

/// 结构同步把主键替换和多列改类型合并为一个批次时，各列的默认值约束同样得以重建。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_rebuilds_defaults_in_combined_sync_batch() {
    let [pool, observer] = live_pools();
    let (schema, table) = ("ddl_sync", "items");
    execute(&observer, &build_create_schema_sql(schema)).await;
    execute(
        &observer,
        "CREATE TABLE ddl_sync.items (\
           id int NOT NULL CONSTRAINT df_id DEFAULT 7 CONSTRAINT pk_items PRIMARY KEY, \
           total int NOT NULL DEFAULT (1 + 2), \
           amount int NOT NULL DEFAULT 1)",
    )
    .await;
    let columns = crate::db_ws::db::sqlserver::get_table_structure(&observer, schema, table)
        .await
        .unwrap();
    let mut statements = vec!["ALTER TABLE ddl_sync.items DROP CONSTRAINT pk_items".to_string()];
    for (current, (default, name)) in columns.iter().zip([
        (None, Some("df_id")),
        (None, None),
        (Some("2"), Some("df_amount")),
    ]) {
        let request = AlterColumnRequest {
            old_name: current.name.clone(),
            new_name: current.name.clone(),
            column_type: "bigint".into(),
            nullable: false,
            default_value: default
                .map(str::to_string)
                .or(current.default_value.clone()),
            extra: String::new(),
            comment: String::new(),
            is_primary: None,
            column_placement: None,
        };
        let sqls = build_alter_column_sqls_with_default_constraint_name(
            schema,
            table,
            current,
            None,
            &request,
            name.map_or(
                DefaultConstraintName::Unspecified,
                DefaultConstraintName::Named,
            ),
        );
        statements.extend(sqls.unwrap());
    }
    statements.push("ALTER TABLE ddl_sync.items ADD CONSTRAINT pk_new PRIMARY KEY (id)".into());
    let observe = || async {
        (
            snapshot(&observer, schema).await,
            default_constraints(&observer, schema, table).await,
        )
    };

    // 最后一条语句失败时，之前各列的改动全部回滚。
    let before = observe().await;
    let mut failing = statements.clone();
    failing.push("ALTER TABLE ddl_sync.items DROP CONSTRAINT missing".into());
    execute_batch(
        &mut pool.get().await.unwrap(),
        &build_atomic_sqlserver_batch(&failing),
    )
    .await
    .unwrap_err();
    assert_eq!(observe().await, before);

    execute(&pool, &build_atomic_sqlserver_batch(&statements)).await;
    let (objects, defaults) = observe().await;
    assert_eq!(
        defaults,
        [
            "amount|df_amount|((2))",
            "id|df_id|((7))",
            "total|system|((1)+(2))",
        ]
    );
    for column in [
        "amount|bigint|((2))|",
        "id|bigint|((7))|",
        "total|bigint|((1)+(2))|",
    ] {
        let expected = format!("{schema}|{table}|{column}");
        assert!(objects.contains(&expected), "{expected}: {objects:?}");
    }
    drop_table(&pool, schema, table).await.unwrap();
    drop_schema(&pool, schema).await.unwrap();
}

/// schema、表和列名含单引号或右方括号时，重命名表和重命名列在真实 SQL Server 上可用。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_renames_tables_and_columns_with_quoted_names() {
    let [pool, observer] = live_pools();
    let schema = "ddl_rename]'x";
    execute(&observer, &build_create_schema_sql(schema)).await;
    for table in ["ta]b'le", "col]umn's"] {
        let create = format!(
            "CREATE TABLE {}.{} ({} int)",
            sqlserver_id(schema),
            sqlserver_id(table),
            sqlserver_id("o]l'd")
        );
        execute(&observer, &create).await;
    }
    let request = AlterColumnRequest {
        old_name: "o]l'd".into(),
        new_name: "n]e'w".into(),
        column_type: "int".into(),
        nullable: true,
        default_value: None,
        extra: String::new(),
        comment: String::new(),
        is_primary: None,
        column_placement: None,
    };
    // 两种操作各用一张表，互不影响，失败时可同时看到两者的结果。
    let results = [
        rename_table(&pool, schema, "ta]b'le", "re]named'").await,
        alter_column(&pool, schema, "col]umn's", &request).await,
    ];
    assert_eq!(results, [Ok(()), Ok(())]);
    assert_eq!(
        snapshot(&observer, schema).await,
        ["col]umn's|n]e'w|int||", "re]named'|o]l'd|int||"].map(|item| format!("{schema}|{item}"))
    );
    for table in ["col]umn's", "re]named'"] {
        drop_table(&pool, schema, table).await.unwrap();
    }
    drop_schema(&pool, schema).await.unwrap();
}

/// schema 中的全部对象（含触发器、约束）、类型和 XML 架构集合。
async fn schema_contents(pool: &SqlServerPool, schema: &str) -> Vec<String> {
    let mut client = pool.get().await.unwrap();
    let rows = client
        .simple_query(format!(
            "SELECT RTRIM(o.type) COLLATE DATABASE_DEFAULT + N'|' + o.name AS item \
             FROM sys.objects o WHERE o.schema_id = SCHEMA_ID({0}) \
             UNION ALL SELECT N'TYPE|' + name FROM sys.types WHERE schema_id = SCHEMA_ID({0}) \
             UNION ALL SELECT N'XML|' + name FROM sys.xml_schema_collections \
             WHERE schema_id = SCHEMA_ID({0}) ORDER BY 1",
            n_str(schema)
        ))
        .await
        .unwrap()
        .into_first_result()
        .await
        .unwrap();
    rows.iter()
        .map(|row| row.get::<&str, _>("item").unwrap().to_string())
        .collect()
}

/// 触发器和约束随所属表或视图转移；其余对象、类型和 XML 架构集合须逐个转移。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_ddl_renames_schema_with_all_object_kinds() {
    let [pool, observer] = live_pools();
    let (old, new) = ("ddl_ren_old", "ddl_ren_new");
    for sql in [
        "CREATE SCHEMA ddl_ren_old",
        "CREATE TYPE ddl_ren_old.[co]]de] FROM varchar(10)",
        "CREATE TYPE ddl_ren_old.id_list AS TABLE (id int)",
        "CREATE XML SCHEMA COLLECTION ddl_ren_old.shape AS \
         N'<xsd:schema xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\"><xsd:element name=\"a\"/></xsd:schema>'",
        "CREATE TABLE ddl_ren_old.items (\
           id int CONSTRAINT pk_items PRIMARY KEY, \
           code ddl_ren_old.[co]]de] CONSTRAINT df_code DEFAULT 'a', \
           body xml(ddl_ren_old.shape), \
           parent int CONSTRAINT fk_items REFERENCES ddl_ren_old.items (id), \
           amount int CONSTRAINT ck_amount CHECK (amount > 0) CONSTRAINT uq_amount UNIQUE)",
        "CREATE TRIGGER ddl_ren_old.items_insert ON ddl_ren_old.items AFTER INSERT AS SELECT 1",
        "CREATE VIEW ddl_ren_old.names AS SELECT id FROM ddl_ren_old.items",
        "CREATE TRIGGER ddl_ren_old.names_insert ON ddl_ren_old.names \
         INSTEAD OF INSERT AS SELECT 1",
        "CREATE SYNONYM ddl_ren_old.alias FOR ddl_ren_old.items",
        "CREATE SEQUENCE ddl_ren_old.numbers AS int",
        "CREATE QUEUE ddl_ren_old.messages",
        "CREATE PROCEDURE ddl_ren_old.load_items @ids ddl_ren_old.id_list READONLY AS SELECT 1",
        "CREATE FUNCTION ddl_ren_old.one() RETURNS int AS BEGIN RETURN 1 END",
    ] {
        execute(&observer, sql).await;
    }
    let before = schema_contents(&observer, old).await;
    assert_eq!(before.len(), 17, "{before:?}");
    rename_schema(&pool, old, new).await.unwrap();
    assert_eq!(schema_contents(&observer, new).await, before);
    assert!(snapshot(&observer, old).await.is_empty());

    for sql in [
        "DROP PROCEDURE ddl_ren_new.load_items",
        "DROP FUNCTION ddl_ren_new.one",
        "DROP QUEUE ddl_ren_new.messages",
        "DROP SEQUENCE ddl_ren_new.numbers",
        "DROP SYNONYM ddl_ren_new.alias",
        "DROP VIEW ddl_ren_new.names",
        "DROP TABLE ddl_ren_new.items",
        "DROP XML SCHEMA COLLECTION ddl_ren_new.shape",
        "DROP TYPE ddl_ren_new.id_list",
        "DROP TYPE ddl_ren_new.[co]]de]",
        "DROP SCHEMA ddl_ren_new",
    ] {
        execute(&observer, sql).await;
    }
}
