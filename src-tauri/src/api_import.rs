//! OpenAPI 解析后的项目数据。所有写入共用同一连接和事务，避免插件连接池切换连接。
use crate::api_vault::ApiVault;
use rusqlite::{functions::FunctionFlags, params, Connection, TransactionBehavior};
use serde::Deserialize;
use std::collections::HashSet;
use tauri::{AppHandle, Manager, State};

#[derive(Deserialize)]
pub(crate) struct ProjectImport {
    target: Option<i64>,
    name: String,
    global_config: String,
    modules: Vec<serde_json::Value>,
    now: i64,
}

fn insert_project(
    db: &mut Connection,
    vault: ApiVault,
    data: ProjectImport,
) -> rusqlite::Result<i64> {
    db.create_scalar_function(
        "api_encrypt",
        2,
        FunctionFlags::SQLITE_DIRECTONLY,
        move |ctx| {
            let field: String = ctx.get(0)?;
            let value: Option<String> = ctx.get(1)?;
            value
                .map(|v| vault.encrypt(&field, &v))
                .transpose()
                .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))
        },
    )?;
    let modules = serde_json::to_string(&data.modules)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let project_id = if let Some(target) = data.target {
        tx.query_row("SELECT id FROM projects WHERE id = ?1", [target], |row| {
            row.get(0)
        })?
    } else {
        let names = tx
            .prepare("SELECT name FROM projects")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let base = match data.name.trim() {
            "" => "未命名项目",
            name => name,
        };
        let mut name = base.to_owned();
        let mut index = 1;
        while names.contains(&name) {
            name = format!("{base} ({index})");
            index += 1;
        }
        tx.execute(
            "INSERT INTO projects(name,sort_order,global_config,created_at,updated_at)
             SELECT ?1, COALESCE(MAX(sort_order), -1)+1, api_encrypt('global_config', ?2), ?3, ?3 FROM projects",
            params![name, data.global_config, data.now],
        )?;
        tx.last_insert_rowid()
    };

    // 只对本事务新建的模块按插入次序编号，重名或 sort_order 相同也能关联正确。
    let previous: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM modules", [], |row| {
        row.get(0)
    })?;
    tx.execute(
        "INSERT INTO modules(project_id,name,sort_order,created_at,updated_at)
         SELECT ?1, COALESCE(NULLIF(trim(value->>'name'), ''), '未命名模块'), value->>'sort_order', ?3, ?3
         FROM json_each(?2) ORDER BY key",
        params![project_id, modules, data.now],
    )?;
    tx.execute(
        "WITH inserted AS (
           SELECT id, row_number() OVER (ORDER BY id) - 1 AS idx
           FROM modules WHERE id > ?1 AND project_id = ?2
         )
         INSERT INTO api_endpoints(module_id,name,protocol,method,url,headers,params,body,sort_order,
             response_status,response_time_ms,response_headers,response_body,created_at,updated_at)
         SELECT inserted.id, COALESCE(NULLIF(trim(e.value->>'name'), ''), '未命名接口'),
                e.value->>'protocol', e.value->>'method', e.value->>'url',
                api_encrypt('headers', e.value->>'headers'), api_encrypt('params', e.value->>'params'),
                api_encrypt('body', e.value->>'body'), e.value->>'sort_order',
                e.value->>'response_status', e.value->>'response_time_ms',
                api_encrypt('response_headers', e.value->>'response_headers'),
                api_encrypt('response_body', e.value->>'response_body'), ?4, ?4
         FROM json_each(?3) m JOIN inserted ON inserted.idx = m.key
         JOIN json_each(m.value, '$.endpoints') e ORDER BY m.key, e.key",
        params![previous, project_id, modules, data.now],
    )?;
    tx.commit()?;
    Ok(project_id)
}

#[tauri::command]
pub(crate) async fn import_api_project(
    app: AppHandle,
    vault: State<'_, ApiVault>,
    payload: ProjectImport,
) -> Result<i64, String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位接口数据库")?
        .join("connect-studio.db");
    let vault = vault.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|e| format!("打开接口数据库失败：{e}"))?;
        insert_project(&mut db, vault, payload).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => "目标项目不存在".to_owned(),
            _ => format!("导入接口项目失败：{e}"),
        })
    })
    .await
    .map_err(|_| "导入接口项目被中断")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn atomic_batch_encrypts_fields_and_maps_duplicate_modules_by_position() {
        let vault = ApiVault::new(&MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![7; 32]),
        )))
        .unwrap();
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("
          CREATE TABLE projects(id INTEGER PRIMARY KEY,name,sort_order,global_config,created_at,updated_at);
          CREATE TABLE modules(id INTEGER PRIMARY KEY AUTOINCREMENT,project_id,name,sort_order,created_at,updated_at);
          CREATE TABLE api_endpoints(id INTEGER PRIMARY KEY,module_id,name,protocol,method,url TEXT NOT NULL,
            headers,params,body,sort_order,response_status,response_time_ms,response_headers,response_body,created_at,updated_at);
          INSERT INTO modules(id) VALUES (30);
          DELETE FROM modules;
        ").unwrap();
        let payload = |target| ProjectImport {
            target,
            name: "P".into(),
            global_config: "config".into(),
            now: 123,
            modules: vec![
                json!({"name":"same","sort_order":0,"endpoints":[{"url":"/a","sort_order":0,"headers":"h","params":"p",
                  "body":"b","response_headers":"rh","response_body":"rb","response_status":200}]}),
                json!({"name":"same","sort_order":0,"endpoints":[{"url":"/b","sort_order":0}]}),
            ],
        };
        let id = insert_project(&mut db, vault.clone(), payload(None)).unwrap();
        insert_project(&mut db, vault.clone(), payload(Some(id))).unwrap();
        let mut bad = payload(None);
        bad.modules[1]["endpoints"][0]["url"] = json!(null);
        assert!(insert_project(&mut db, vault.clone(), bad).is_err());
        let counts: (i64, i64, i64) = db.query_row(
            "SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM modules), (SELECT count(*) FROM api_endpoints)",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(counts, (1, 4, 4));
        let rows: String = db
            .query_row(
                "SELECT group_concat(module_id || url, ',') FROM api_endpoints ORDER BY id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, "31/a,32/b,33/a,34/b");
        let raw: String = db.query_row("SELECT json_array(global_config,headers,params,body,response_headers,response_body)
            FROM projects,api_endpoints WHERE response_status=200 LIMIT 1", [], |r| r.get(0)).unwrap();
        let values: Vec<String> = serde_json::from_str(&raw).unwrap();
        assert_eq!(raw.matches("cs-api-enc:v1:").count(), 6);
        assert_eq!(vault.decrypt("response_body", &values[5]).unwrap(), "rb");
    }
}
