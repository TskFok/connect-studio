use crate::master_key::{KeyDomain, MasterKeyProvider};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand_core::{OsRng, RngCore};
use rusqlite::{functions::FunctionFlags, Connection, TransactionBehavior};
use tauri::{AppHandle, Manager, State};

const PREFIX: &str = "cs-api-enc:v1:";
const NONCE_LEN: usize = 12;
const INVALID: &str = "API 敏感字段解密失败，密钥不匹配、版本不支持或数据已损坏";

#[derive(Clone)]
pub(crate) struct ApiVault(Aes256Gcm);

impl ApiVault {
    pub(crate) fn new(provider: &MasterKeyProvider) -> Result<Self, String> {
        // 终端库初始化已创建或验证统一主密钥，API 不另行创建。
        let key = provider
            .derive_key(KeyDomain::ApiVault, false)
            .map_err(|e| e.to_string())?;
        Ok(Self(Aes256Gcm::new((&key).into())))
    }

    // 写入端始终接收业务明文，不能因用户输入恰好有信封前缀就跳过加密。
    pub(crate) fn encrypt(&self, field: &str, plain: &str) -> Result<String, String> {
        if plain.is_empty() {
            return Ok(String::new());
        }
        let mut nonce = [0; NONCE_LEN];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| "生成 API 加密随机数失败")?;
        let encrypted = self
            .0
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plain.as_bytes(),
                    aad: field.as_bytes(),
                },
            )
            .map_err(|_| "API 敏感字段加密失败")?;
        Ok(format!(
            "{PREFIX}{}",
            STANDARD.encode([&nonce[..], &encrypted].concat())
        ))
    }

    pub(crate) fn decrypt(&self, field: &str, value: &str) -> Result<String, String> {
        if !value.starts_with("cs-api-enc:") {
            return Ok(value.to_owned());
        }
        let bytes = STANDARD
            .decode(value.strip_prefix(PREFIX).ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        if bytes.len() < NONCE_LEN + 16 {
            return Err(INVALID.into());
        }
        let (nonce, ciphertext) = bytes.split_at(NONCE_LEN);
        let plain = self
            .0
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: field.as_bytes(),
                },
            )
            .map_err(|_| INVALID)?;
        String::from_utf8(plain).map_err(|_| INVALID.into())
    }

    fn migrate(&self, db: &mut Connection) -> rusqlite::Result<()> {
        let vault = self.clone();
        db.create_scalar_function(
            "api_protect",
            2,
            FunctionFlags::SQLITE_DIRECTONLY,
            move |ctx| {
                let field: String = ctx.get(0)?;
                let value: Option<String> = ctx.get(1)?;
                match value {
                    Some(v) if !v.starts_with("cs-api-enc:") => vault
                        .encrypt(&field, &v)
                        .map(Some)
                        .map_err(|e| rusqlite::Error::UserFunctionError(e.into())),
                    other => Ok(other),
                }
            },
        )?;
        db.pragma_update(None, "secure_delete", "ON")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // 只从常量构造四条集合更新，在 SQLite 内流式处理大响应，避免逐行往返或整库载入内存。
        let requests = ["headers", "params", "body"];
        let responses = [
            "headers",
            "params",
            "body",
            "response_headers",
            "response_body",
        ];
        let sql: String = [
            ("projects", &["global_config"][..]),
            ("favorites", &requests[..]),
            ("api_endpoints", &responses[..]),
            ("request_history", &responses[..]),
        ]
        .into_iter()
        .map(|(table, fields)| {
            let assignments = fields
                .iter()
                .map(|f| format!("{f} = api_protect('{f}', {f})"))
                .collect::<Vec<_>>()
                .join(", ");
            let legacy = fields
                .iter()
                .map(|f| format!("({f} <> '' AND {f} NOT GLOB 'cs-api-enc:*')"))
                .collect::<Vec<_>>()
                .join(" OR ");
            format!("UPDATE {table} SET {assignments} WHERE {legacy};")
        })
        .collect();
        tx.execute_batch(&sql)?;
        tx.commit()
    }
}

#[tauri::command]
pub(crate) async fn migrate_api_vault(
    app: AppHandle,
    vault: State<'_, ApiVault>,
) -> Result<(), String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位接口数据库")?
        .join("connect-studio.db");
    let vault = vault.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|e| format!("打开接口数据库失败：{e}"))?;
        vault
            .migrate(&mut db)
            .map_err(|e| format!("升级 API 敏感字段失败：{e}"))
    })
    .await
    .map_err(|_| "API 数据迁移被中断")?
}

#[tauri::command]
pub(crate) async fn api_vault_fields(
    vault: State<'_, ApiVault>,
    encrypt: bool,
    fields: Vec<(String, String)>,
) -> Result<Vec<String>, String> {
    fields
        .into_iter()
        .map(|(field, value)| {
            if encrypt {
                vault.encrypt(&field, &value)
            } else {
                vault.decrypt(&field, &value)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::test_support::MemoryMasterKeyStore;
    use std::sync::Arc;

    fn vault() -> ApiVault {
        ApiVault::new(&MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![7; 32]),
        )))
        .unwrap()
    }

    #[test]
    fn envelopes_are_randomized_authenticated_and_bound_to_the_column() {
        let vault = vault();
        let value = vault.encrypt("body", "秘密").unwrap();
        assert_ne!(value, vault.encrypt("body", "秘密").unwrap());
        assert_eq!(vault.decrypt("body", &value).unwrap(), "秘密");
        assert!(vault.decrypt("headers", &value).is_err());
        assert!(vault.decrypt("body", &value[..value.len() - 4]).is_err());
        assert!(vault.decrypt("body", "cs-api-enc:v2:bad").is_err());
        assert_eq!(vault.decrypt("headers", "plain").unwrap(), "plain");
        assert_eq!(vault.encrypt("body", "").unwrap(), "");
        let literal = "cs-api-enc:v1:literal user input";
        assert_eq!(
            vault
                .decrypt("body", &vault.encrypt("body", literal).unwrap())
                .unwrap(),
            literal
        );
    }

    #[test]
    fn migration_upgrades_all_tables_once_and_preserves_null_and_empty_values() {
        let vault = vault();
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE projects(global_config TEXT);
            CREATE TABLE api_endpoints(headers, params, body, response_headers, response_body);
            CREATE TABLE favorites(headers, params, body);
            CREATE TABLE request_history(headers, params, body, response_headers, response_body);
            INSERT INTO projects VALUES ('{}');
            INSERT INTO api_endpoints VALUES ('1','2','3','4','5');
            INSERT INTO favorites VALUES ('6','7','8');
            INSERT INTO request_history VALUES ('9','10','11','12','13'), (NULL,'',NULL,NULL,NULL);
        ",
        )
        .unwrap();
        vault.migrate(&mut db).unwrap();
        let raw: String = db.query_row(
            "SELECT json_array(p.global_config, e.headers, e.params, e.body, e.response_headers,
             e.response_body, f.headers, f.params, f.body, h.headers, h.params, h.body, h.response_headers, h.response_body)
             FROM projects p, api_endpoints e, favorites f, request_history h WHERE h.headers IS NOT NULL",
            [], |row| row.get(0)).unwrap();
        assert_eq!(raw.matches("cs-api-enc:v1:").count(), 14);
        let changes = db.total_changes();
        vault.migrate(&mut db).unwrap();
        assert_eq!(changes, db.total_changes());
        let body: String = db
            .query_row(
                "SELECT response_body FROM request_history WHERE headers IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(vault.decrypt("response_body", &body).unwrap(), "13");
        assert!(db
            .query_row(
                "SELECT headers IS NULL AND params = '' FROM request_history WHERE rowid = 2",
                [],
                |row| row.get::<_, bool>(0)
            )
            .unwrap());
    }
}
