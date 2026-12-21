use serde::{Deserialize, Serialize};

fn default_keepalive_interval_secs() -> u32 {
    30
}

fn default_keepalive_max() -> u32 {
    3
}

fn default_is_important() -> bool {
    false
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename = "TerminalConnectionInfo")]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
    pub group_id: Option<String>,
    /// 客户端发送 SSH keepalive 的间隔（秒）。0 表示关闭（与 OpenSSH 不设 ServerAlive 类似）。
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u32,
    /// 连续多少次 keepalive 未收到任何服务端数据则断开；建议 3。
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: u32,
    /// 是否为重点连接，用于在连接列表中突出边框。
    #[serde(default = "default_is_important")]
    pub is_important: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSummary {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    pub group_id: Option<String>,
    pub keepalive_interval_secs: u32,
    pub keepalive_max: u32,
    pub is_important: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum AuthType {
    Password,
    Key,
    #[serde(rename = "key_password")]
    KeyPassword,
}

impl AuthType {
    pub fn as_str(&self) -> &str {
        match self {
            AuthType::Password => "password",
            AuthType::Key => "key",
            AuthType::KeyPassword => "key_password",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "key" => AuthType::Key,
            "key_password" => AuthType::KeyPassword,
            _ => AuthType::Password,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename = "TerminalConnectionGroup")]
#[serde(rename_all = "camelCase")]
pub struct ConnectionGroup {
    pub id: String,
    pub name: String,
    pub color: String,
    pub created_at: i64,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateConnectionRequest {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
    pub group_id: Option<String>,
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u32,
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: u32,
    #[serde(default = "default_is_important")]
    pub is_important: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConnectionRequest {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
    pub group_id: Option<String>,
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u32,
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: u32,
    #[serde(default = "default_is_important")]
    pub is_important: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CreateGroupRequest {
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct UpdateGroupRequest {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReorderGroupsRequest {
    pub group_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReorderConnectionsRequest {
    pub group_id: Option<String>,
    pub connection_ids: Vec<String>,
}

/// 连接备份明文载荷（仅存在于加密后的密文内）。
#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionExportFile {
    pub version: u32,
    pub exported_at: i64,
    pub groups: Vec<ConnectionGroup>,
    pub connections: Vec<ConnectionInfo>,
}

/// 写入磁盘的加密连接备份（version 2）。
#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionEncryptedExportFile {
    pub version: u32,
    pub exported_at: i64,
    pub ciphertext: String,
}

#[cfg(test)]
pub const CONNECTION_EXPORT_FILE_VERSION: u32 = 1;
#[cfg(test)]
pub const CONNECTION_ENCRYPTED_EXPORT_FILE_VERSION: u32 = 2;

#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportConnectionsResult {
    pub exported_groups: usize,
    pub exported_connections: usize,
}

#[cfg(test)]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename = "TerminalImportConnectionsResult")]
#[serde(rename_all = "camelCase")]
pub struct ImportConnectionsResult {
    pub imported_groups: usize,
    pub skipped_groups: usize,
    pub imported_connections: usize,
    pub skipped_connections: usize,
}

fn default_terminal_dynamic_wallpaper_opacity() -> u32 {
    40
}

fn default_terminal_charset() -> String {
    "utf-8".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename = "TerminalAppSettings")]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub font_size: u32,
    pub font_family: String,
    pub theme: String,
    /// SSH 终端配色：`legacy` 为应用内置默认；`dynamic` 为壁纸取色；其余 id 与 Symphony `themes/<id>` 一致。
    pub terminal_color_scheme: String,
    /// Dynamic（Matugen 风格）：用于取色的壁纸路径；需本机可读。
    #[serde(default)]
    pub terminal_dynamic_wallpaper_path: String,
    /// 由壁纸生成的 xterm 主题 JSON，在 `terminal_color_scheme == dynamic` 时使用。
    #[serde(default)]
    pub terminal_dynamic_theme_json: String,
    /// Dynamic：终端区域壁纸层不透明度 0–100（0 为不显示壁纸；需已选壁纸且方案为 dynamic）。
    #[serde(default = "default_terminal_dynamic_wallpaper_opacity")]
    pub terminal_dynamic_wallpaper_opacity: u32,
    pub terminal_cursor_style: String,
    /// xterm 滚动缓冲区保留的历史行数（不含视口），超出后最早行被丢弃。
    pub terminal_scrollback_lines: u32,
    /// 默认关闭：为 true 时收集诊断缓冲与 `log` 路由日志。
    #[serde(default)]
    pub diagnostic_logging_enabled: bool,
    /// 远程终端字符集：`utf-8`、`gbk`、`gb2312`、`gb18030`、`big5`。
    #[serde(default = "default_terminal_charset")]
    pub terminal_charset: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            font_size: 14,
            font_family: "Menlo, Monaco, 'Courier New', monospace".to_string(),
            theme: "system".to_string(),
            terminal_color_scheme: "legacy".to_string(),
            terminal_dynamic_wallpaper_path: String::new(),
            terminal_dynamic_theme_json: String::new(),
            terminal_dynamic_wallpaper_opacity: default_terminal_dynamic_wallpaper_opacity(),
            terminal_cursor_style: "block".to_string(),
            terminal_scrollback_lines: 50_000,
            diagnostic_logging_enabled: false,
            terminal_charset: default_terminal_charset(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_auth_type_roundtrip() {
        assert_eq!(AuthType::from_str("password"), AuthType::Password);
        assert_eq!(AuthType::from_str("key"), AuthType::Key);
        assert_eq!(AuthType::from_str("key_password"), AuthType::KeyPassword);
        assert_eq!(AuthType::KeyPassword.as_str(), "key_password");
    }

    #[test]
    fn test_auth_type_key_password_json() {
        let json = r#""key_password""#;
        let t: AuthType = serde_json::from_str(json).unwrap();
        assert!(matches!(t, AuthType::KeyPassword));
    }

    #[test]
    fn test_connection_request_json_omits_keepalive_uses_default() {
        let json = r#"{"host":"h","port":22,"username":"u","authType":"password","password":null,"privateKey":null,"privateKeyPassphrase":null}"#;
        let r: TestConnectionRequest = serde_json::from_str(json).unwrap();
        assert_eq!(r.keepalive_interval_secs, 30);
        assert_eq!(r.keepalive_max, 3);
        assert_eq!(r.session_id, None);
    }

    #[test]
    fn test_connection_request_reads_optional_session_id() {
        let json = r#"{"host":"h","port":22,"username":"u","authType":"key","password":null,"privateKey":"~/.ssh/id_ed25519","privateKeyPassphrase":null,"sessionId":"test-sid-1"}"#;
        let r: TestConnectionRequest = serde_json::from_str(json).unwrap();
        assert_eq!(r.session_id.as_deref(), Some("test-sid-1"));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectRequest {
    pub connection_id: String,
    pub session_id: String,
    pub cols: u32,
    pub rows: u32,
    #[serde(default)]
    pub output_flow_control: bool,
}

#[cfg(test)]
mod ssh_connect_request_tests {
    use super::SshConnectRequest;

    #[test]
    fn output_flow_control_defaults_to_disabled_for_existing_callers() {
        let json = r#"{"connectionId":"c","sessionId":"s","cols":80,"rows":24}"#;

        let request: SshConnectRequest = serde_json::from_str(json).unwrap();

        assert!(!request.output_flow_control);
    }

    #[test]
    fn output_flow_control_reads_camel_case_true() {
        let json =
            r#"{"connectionId":"c","sessionId":"s","cols":80,"rows":24,"outputFlowControl":true}"#;

        let request: SshConnectRequest = serde_json::from_str(json).unwrap();

        assert!(request.output_flow_control);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionRequest {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
    #[serde(default = "default_keepalive_interval_secs")]
    pub keepalive_interval_secs: u32,
    #[serde(default = "default_keepalive_max")]
    pub keepalive_max: u32,
    /// 可选的前端测试会话标识，用于在取消或关闭编辑页时及时中止进行中的测试连接。
    #[serde(default)]
    pub session_id: Option<String>,
}

/// SFTP 上传/下载请求（`remote_name` 为相对于 `remote_base_dir` 的相对路径，不得含 `..`）。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SftpTransferRequest {
    pub session_id: String,
    pub remote_base_dir: String,
    pub remote_name: String,
    pub local_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileEntry {
    pub name: String,
    #[serde(default)]
    pub path: String,
    pub is_directory: bool,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub modified_at: Option<i64>,
    #[serde(default)]
    pub permissions: Option<String>,
}

/// 远程 shell 当前目录下的条目（由 `pwd` + `ls` 得到，与交互 shell 状态一致）。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirSnapshot {
    pub cwd: String,
    pub entries: Vec<RemoteFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SftpSessionIdRequest {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum FileTransferDirection {
    Upload,
    Download,
}

impl FileTransferDirection {
    pub fn as_str(&self) -> &str {
        match self {
            FileTransferDirection::Upload => "upload",
            FileTransferDirection::Download => "download",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "download" => FileTransferDirection::Download,
            _ => FileTransferDirection::Upload,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum FileTransferStatus {
    Running,
    Success,
    Failed,
}

impl FileTransferStatus {
    pub fn from_str(s: &str) -> Self {
        match s {
            "success" => FileTransferStatus::Success,
            "failed" => FileTransferStatus::Failed,
            _ => FileTransferStatus::Running,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalFileEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub size: Option<u64>,
    pub modified_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalDirSnapshot {
    pub cwd: String,
    pub parent: Option<String>,
    pub entries: Vec<LocalFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferListLocalDirRequest {
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferListRemoteDirRequest {
    pub session_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferUploadRequest {
    pub transfer_id: String,
    pub session_id: String,
    pub connection_id: String,
    pub local_path: String,
    pub remote_dir: String,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferDownloadRequest {
    pub transfer_id: String,
    pub session_id: String,
    pub connection_id: String,
    pub remote_path: String,
    pub local_dir: String,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferCancelRequest {
    pub transfer_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferListHistoryRequest {
    pub connection_id: String,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferHistory {
    pub id: String,
    pub connection_id: String,
    pub direction: FileTransferDirection,
    pub local_path: String,
    pub local_dir: String,
    pub remote_path: String,
    pub remote_dir: String,
    pub file_name: String,
    pub total_bytes: u64,
    pub status: FileTransferStatus,
    pub error_message: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub duration_ms: Option<i64>,
    pub average_speed_bps: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferProgressPayload {
    pub transfer_id: String,
    pub direction: FileTransferDirection,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub progress: f64,
    pub status: FileTransferStatus,
    pub message: Option<String>,
}

/// 终端 `ssh-close-*` 事件负载（前端可区分本地关标签与服务端断开）。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SshClosePayload {
    /// `remote`：对端关闭 SSH 通道、EOF 或网络中断（非用户点击断开）。
    pub reason: String,
}
