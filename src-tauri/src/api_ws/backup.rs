//! 接口工作台的整体备份接口。
//!
//! 接口数据库以 `api_backup` 的名称附加到终端库的连接上，两者在同一个事务中写入。

use super::vault::ApiVault;
use crate::shared::backup::{invalid, sql_error, Mode};
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use tauri::{AppHandle, Manager, Runtime};

macro_rules! row {
    ($name:ident, $fields:ident, {$($field:ident: $type:ty),+ $(,)?}) => {
        #[derive(Clone, Serialize, Deserialize, specta::Type)]
        struct $name { $( $field: $type ),+ }
        const $fields: &[&str] = &[$(stringify!($field)),+];
    };
}

row!(ProjectRow, PROJECT, {
    id: i64, name: String, sort_order: i64, global_config: String, created_at: i64, updated_at: i64,
});
row!(ModuleRow, MODULE, {
    id: i64, project_id: i64, name: String, sort_order: i64, created_at: i64, updated_at: i64,
});
row!(EndpointRow, ENDPOINT, {
    id: i64, module_id: i64, name: String, protocol: String, method: Option<String>,
    url: String, headers: Option<String>, params: Option<String>, body: Option<String>,
    sort_order: i64, created_at: i64, updated_at: i64, response_status: Option<i64>,
    response_time_ms: Option<f64>, response_headers: Option<String>, response_body: Option<String>,
});
row!(FavoriteRow, FAVORITE, {
    id: i64, name: String, protocol: String, method: Option<String>, url: String,
    headers: Option<String>, params: Option<String>, body: Option<String>,
    created_at: i64, updated_at: i64,
});

#[derive(Clone, Serialize, Deserialize, specta::Type)]
struct Project {
    #[serde(flatten)]
    row: ProjectRow,
    modules: Vec<Module>,
}

#[derive(Clone, Serialize, Deserialize, specta::Type)]
struct Module {
    #[serde(flatten)]
    row: ModuleRow,
    endpoints: Vec<EndpointRow>,
}

#[derive(Default, Serialize, Deserialize, specta::Type)]
pub(crate) struct ApiBackup {
    projects: Vec<Project>,
    favorites: Vec<FavoriteRow>,
}

/// 把接口数据库附加到 `conn` 后执行 `operation`，结束时分离。
pub(crate) fn with_attached<R: Runtime, T>(
    app: &AppHandle<R>,
    conn: &mut Connection,
    operation: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位接口项目数据库。")?
        .join("connect-studio.db");
    if !path.is_file() {
        return Err("接口项目数据库尚未初始化。".into());
    }
    conn.execute(
        "ATTACH DATABASE ?1 AS api_backup",
        [path.to_str().ok_or("接口数据库路径无效。")?],
    )
    .map_err(sql_error)?;
    let result = operation(conn);
    let detached = conn
        .execute_batch("DETACH DATABASE api_backup")
        .map_err(sql_error);
    match result {
        Ok(value) => detached.map(|()| value),
        Err(error) => Err(error),
    }
}

/// 读取附加的接口数据库，敏感字段已解密。
pub(crate) fn export<R: Runtime>(
    app: &AppHandle<R>,
    conn: &Connection,
) -> Result<ApiBackup, String> {
    read(conn, &app.state::<ApiVault>())
}

/// 写入附加的接口数据库，敏感字段用本机密钥重新加密。
pub(crate) fn import<R: Runtime>(
    app: &AppHandle<R>,
    conn: &Connection,
    backup: ApiBackup,
    mode: Mode,
) -> Result<(), String> {
    write(conn, backup, mode, &app.state::<ApiVault>())
}

fn read_rows<T: DeserializeOwned>(
    conn: &Connection,
    table: &str,
    columns: &[&str],
    order: &str,
) -> Result<Vec<T>, String> {
    let fields = columns
        .iter()
        .map(|column| format!("'{column}', {column}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT json_group_array(json_object({fields})) FROM (SELECT * FROM api_backup.{table} ORDER BY {order})");
    let json: String = conn
        .query_row(&sql, [], |row| row.get(0))
        .map_err(api_error)?;
    serde_json::from_str(&json).map_err(|_| invalid("接口数据库记录"))
}

pub(crate) fn read(conn: &Connection, vault: &ApiVault) -> Result<ApiBackup, String> {
    let projects: Vec<ProjectRow> = read_rows(conn, "projects", PROJECT, "sort_order, id")?;
    let modules: Vec<ModuleRow> = read_rows(conn, "modules", MODULE, "sort_order, id")?;
    let endpoints: Vec<EndpointRow> = read_rows(conn, "api_endpoints", ENDPOINT, "sort_order, id")?;
    let mut by_module = BTreeMap::<_, Vec<_>>::new();
    for row in endpoints {
        by_module.entry(row.module_id).or_default().push(row);
    }
    let mut by_project = BTreeMap::<_, Vec<_>>::new();
    for row in modules {
        let endpoints = by_module.remove(&row.id).unwrap_or_default();
        by_project
            .entry(row.project_id)
            .or_default()
            .push(Module { row, endpoints });
    }
    let mut backup = ApiBackup {
        projects: projects
            .into_iter()
            .map(|row| Project {
                modules: by_project.remove(&row.id).unwrap_or_default(),
                row,
            })
            .collect(),
        favorites: read_rows(conn, "favorites", FAVORITE, "id")?,
    };
    backup.transform_fields(|field, value| vault.decrypt(field, value))?;
    Ok(backup)
}

fn valid_id(ids: &mut HashSet<i64>, id: i64) -> bool {
    id > 0 && ids.insert(id)
}

impl ApiBackup {
    // 备份中始终保存可跨设备迁移的业务值，外层密码负责整个文件的加密。
    fn transform_fields(
        &mut self,
        transform: impl Fn(&str, &str) -> Result<String, String>,
    ) -> Result<(), String> {
        let optional = |field: &str, value: &mut Option<String>| -> Result<(), String> {
            if let Some(text) = value {
                *text = transform(field, text)?;
            }
            Ok(())
        };
        for project in &mut self.projects {
            project.row.global_config = transform("global_config", &project.row.global_config)?;
            for ep in project.modules.iter_mut().flat_map(|m| &mut m.endpoints) {
                optional("headers", &mut ep.headers)?;
                optional("params", &mut ep.params)?;
                optional("body", &mut ep.body)?;
                optional("response_headers", &mut ep.response_headers)?;
                optional("response_body", &mut ep.response_body)?;
            }
        }
        for favorite in &mut self.favorites {
            optional("headers", &mut favorite.headers)?;
            optional("params", &mut favorite.params)?;
            optional("body", &mut favorite.body)?;
        }
        Ok(())
    }

    /// 项目数、模块数、接口数、收藏数。
    pub(crate) fn counts(&self) -> (usize, usize, usize, usize) {
        let modules = self.projects.iter().flat_map(|p| &p.modules);
        (
            self.projects.len(),
            modules.clone().count(),
            modules.map(|m| m.endpoints.len()).sum(),
            self.favorites.len(),
        )
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        let (mut projects, mut modules, mut endpoints, mut favorites) = Default::default();
        for project in &self.projects {
            if !valid_id(&mut projects, project.row.id)
                || !serde_json::from_str::<serde_json::Value>(&project.row.global_config)
                    .is_ok_and(|v| v.is_object())
            {
                return Err(invalid("接口项目或全局配置"));
            }
            for module in &project.modules {
                if module.row.project_id != project.row.id || !valid_id(&mut modules, module.row.id)
                {
                    return Err(invalid("接口项目模块"));
                }
                for endpoint in &module.endpoints {
                    if endpoint.module_id != module.row.id || !valid_id(&mut endpoints, endpoint.id)
                    {
                        return Err(invalid("接口项目请求"));
                    }
                }
            }
        }
        if self
            .favorites
            .iter()
            .any(|row| !valid_id(&mut favorites, row.id))
        {
            return Err(invalid("接口收藏"));
        }
        Ok(())
    }
}

fn api_error(error: rusqlite::Error) -> String {
    format!("接口数据库操作失败：{error}")
}

fn insert_rows<T: Serialize>(
    conn: &Connection,
    table: &str,
    columns: &[&str],
    rows: &[T],
) -> Result<(), String> {
    let fields = columns
        .iter()
        .map(|column| format!("json_extract(value, '$.{column}')"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO api_backup.{table} ({}) SELECT {fields} FROM json_each(?1)",
        columns.join(", ")
    );
    conn.execute(
        &sql,
        [serde_json::to_string(rows).map_err(|_| invalid("接口项目编码"))?],
    )
    .map_err(api_error)?;
    Ok(())
}

fn next(value: &mut i64) -> Result<i64, String> {
    *value = value
        .checked_add(1)
        .ok_or_else(|| invalid("接口记录编号超出范围"))?;
    Ok(*value)
}

pub(crate) fn write(
    conn: &Connection,
    mut backup: ApiBackup,
    mode: Mode,
    vault: &ApiVault,
) -> Result<(), String> {
    backup.transform_fields(|field, value| vault.encrypt(field, value))?;
    let (mut project_id, mut module_id, mut endpoint_id, mut favorite_id, mut sort_order) = conn
        .query_row(
            "SELECT
            COALESCE((SELECT seq FROM api_backup.sqlite_sequence WHERE name = 'projects'), 0),
            COALESCE((SELECT seq FROM api_backup.sqlite_sequence WHERE name = 'modules'), 0),
            COALESCE((SELECT seq FROM api_backup.sqlite_sequence WHERE name = 'api_endpoints'), 0),
            COALESCE((SELECT seq FROM api_backup.sqlite_sequence WHERE name = 'favorites'), 0),
            COALESCE((SELECT MAX(sort_order) FROM api_backup.projects), -1)",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .map_err(api_error)?;
    let (mut projects, mut modules, mut endpoints) = (Vec::new(), Vec::new(), Vec::new());
    let mut favorites = backup.favorites;
    for mut project in backup.projects {
        // Project editors and pending HTTP responses can still hold old row IDs.
        // Allocate fresh IDs in both modes to keep late writes off restored rows.
        project.row.id = next(&mut project_id)?;
        if mode == Mode::Merge {
            project.row.sort_order = next(&mut sort_order)?;
        }
        for mut module in project.modules {
            module.row.id = next(&mut module_id)?;
            module.row.project_id = project.row.id;
            for mut endpoint in module.endpoints {
                endpoint.id = next(&mut endpoint_id)?;
                endpoint.module_id = module.row.id;
                endpoints.push(endpoint);
            }
            modules.push(module.row);
        }
        projects.push(project.row);
    }
    for favorite in &mut favorites {
        favorite.id = next(&mut favorite_id)?;
    }
    if mode == Mode::Replace {
        conn.execute_batch(
            "DELETE FROM api_backup.api_endpoints;
            DELETE FROM api_backup.modules;
            DELETE FROM api_backup.projects;
            DELETE FROM api_backup.favorites;",
        )
        .map_err(api_error)?;
    }
    insert_rows(conn, "projects", PROJECT, &projects)?;
    insert_rows(conn, "modules", MODULE, &modules)?;
    insert_rows(conn, "api_endpoints", ENDPOINT, &endpoints)?;
    insert_rows(conn, "favorites", FAVORITE, &favorites)
}
