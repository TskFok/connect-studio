//! 终端工作台 SSH 主机桥接：Redis 隧道复用终端主机时，凭据由 `terminal::tunnel_host` 解析。

use std::sync::Arc;

use futures_util::future::BoxFuture;
use tauri::AppHandle;

use crate::shared::ssh_transport::{SshHost, SshHostError};

pub(crate) trait TerminalSshResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> BoxFuture<'a, Result<SshHost, SshHostError>>;
}

struct AppHandleTerminalSshResolver {
    app_handle: AppHandle,
}

impl TerminalSshResolver for AppHandleTerminalSshResolver {
    fn resolve<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> BoxFuture<'a, Result<SshHost, SshHostError>> {
        Box::pin(crate::terminal::tunnel_host::resolve(
            &self.app_handle,
            connection_id,
        ))
    }
}

pub(crate) fn app_handle_resolver(app_handle: AppHandle) -> Arc<dyn TerminalSshResolver> {
    Arc::new(AppHandleTerminalSshResolver { app_handle })
}
