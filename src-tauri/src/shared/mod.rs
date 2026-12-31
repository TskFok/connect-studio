//! 公共层：各工作台与外壳共用、没有业务含义的能力。
//!
//! 依赖方向为 外壳 / 启动 / 整体备份 → 各工作台 → 公共层。
//! 公共层不引用任何工作台；需要某个工作台提供的能力时，在此定义接口，由启动时注入实现。

pub(crate) mod backup;
pub(crate) mod clipboard;
pub(crate) mod local_paths;
pub(crate) mod logging;
pub(crate) mod master_key;
pub(crate) mod private_files;
pub(crate) mod secrets;
pub(crate) mod ssh_transport;
pub(crate) mod system_proxy;
pub(crate) mod terminal_hosts;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod tls;
