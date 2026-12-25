use parking_lot::Mutex;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const CANCELLED: &str = "表数据加载已中断";
const RETAIN_FOR: Duration = Duration::from_secs(60);
const MAX_RETAINED: usize = 256;
type QueryKey = (String, String);

#[derive(Clone)]
pub struct QueryCancellation {
    requested: watch::Sender<bool>,
    message: &'static str,
}

impl Default for QueryCancellation {
    fn default() -> Self {
        Self {
            requested: watch::channel(false).0,
            message: CANCELLED,
        }
    }
}

impl QueryCancellation {
    /// `message` 是取消后返回给用户的说明。
    pub(crate) fn with_message(message: &'static str) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }

    pub fn is_cancelled(&self) -> bool {
        *self.requested.borrow()
    }
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(self.message.into())
        } else {
            Ok(())
        }
    }
    pub(crate) fn cancel(&self) {
        self.requested.send_replace(true);
    }
    pub async fn run<T>(
        &self,
        future: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let mut requested = self.requested.subscribe();
        self.check()?;
        tokio::select! {
            biased;
            _ = requested.changed() => Err(self.message.into()),
            result = future => { self.check()?; result }
        }
    }
}

enum Entry {
    Running(QueryCancellation),
    Pending(Instant),
    Finished(Instant),
}

#[derive(Clone, Default)]
pub struct QueryRegistry {
    entries: Arc<Mutex<HashMap<QueryKey, Entry>>>,
}

impl QueryRegistry {
    pub fn register(
        &self,
        connection: &str,
        execution: Option<&str>,
    ) -> Result<QueryGuard, String> {
        self.register_with_message(connection, execution, CANCELLED)
    }

    pub(crate) fn register_with_message(
        &self,
        connection: &str,
        execution: Option<&str>,
        message: &'static str,
    ) -> Result<QueryGuard, String> {
        let cancellation = QueryCancellation::with_message(message);
        let key = execution.map(|execution| (connection.to_string(), execution.to_string()));
        if let Some(key) = &key {
            let mut entries = self.entries.lock();
            Self::prune(&mut entries);
            match entries.get(key) {
                Some(Entry::Running(_) | Entry::Finished(_)) => {
                    return Err("任务执行标识已使用".into())
                }
                Some(Entry::Pending(_)) => cancellation.cancel(),
                None => {}
            }
            entries.insert(key.clone(), Entry::Running(cancellation.clone()));
        }
        Ok(QueryGuard {
            cancellation,
            key,
            registry: self.clone(),
        })
    }

    /// 未登记的取消短暂保留，覆盖 IPC 取消命令先于查询命令执行的竞态。
    pub fn cancel(&self, connection: &str, execution: &str) -> bool {
        let mut entries = self.entries.lock();
        Self::prune(&mut entries);
        let key = (connection.to_string(), execution.to_string());
        match entries.get(&key) {
            Some(Entry::Running(token)) if !token.is_cancelled() => token.cancel(),
            Some(_) => return false,
            None => {
                entries.insert(key, Entry::Pending(Instant::now()));
            }
        }
        Self::prune(&mut entries);
        true
    }

    fn prune(entries: &mut HashMap<QueryKey, Entry>) {
        entries.retain(|_, entry| match entry {
            Entry::Running(_) => true,
            Entry::Pending(at) | Entry::Finished(at) => at.elapsed() < RETAIN_FOR,
        });
        let mut retained: Vec<_> = entries
            .iter()
            .filter_map(|(key, entry)| match entry {
                Entry::Running(_) => None,
                Entry::Pending(at) | Entry::Finished(at) => Some((key.clone(), *at)),
            })
            .collect();
        if retained.len() > MAX_RETAINED {
            retained.sort_unstable_by_key(|(_, at)| *at);
            let excess = retained.len() - MAX_RETAINED;
            for (key, _) in retained.into_iter().take(excess) {
                entries.remove(&key);
            }
        }
    }
}

pub struct QueryGuard {
    pub cancellation: QueryCancellation,
    key: Option<QueryKey>,
    registry: QueryRegistry,
}

impl QueryGuard {
    /// 是否带有执行标识；没有标识的查询无法被取消。
    pub fn is_registered(&self) -> bool {
        self.key.is_some()
    }

    /// 先在注册表中关闭取消窗口，再检查最后一次请求，避免取消与文件替换同时成功。
    pub(crate) fn finish(self) -> Result<(), String> {
        let cancellation = self.cancellation.clone();
        drop(self);
        cancellation.check()
    }
}

impl Drop for QueryGuard {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut entries = self.registry.entries.lock();
            entries.insert(key, Entry::Finished(Instant::now()));
            QueryRegistry::prune(&mut entries);
        }
    }
}

// 表查询沿用原有接口，SQL 文件任务共用同一套通知、登记和清理逻辑。
pub type TableQueryCancellation = QueryCancellation;
pub type TableQueryRegistry = QueryRegistry;
pub type TableQueryGuard = QueryGuard;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::time::Duration;

    #[test]
    fn repeated_cancellation_is_rejected_before_and_after_registration() {
        let registry = TableQueryRegistry::default();
        assert!(registry.cancel("import", "pending"));
        assert!(!registry.cancel("import", "pending"));
        let guard = registry.register("import", Some("pending")).unwrap();
        assert!(guard.cancellation.is_cancelled());
        assert!(!registry.cancel("import", "pending"));
        drop(guard);
        assert!(!registry.cancel("import", "pending"));

        let guard = registry.register("export", Some("running")).unwrap();
        assert!(registry.cancel("export", "running"));
        assert!(guard.cancellation.is_cancelled());
        assert!(!registry.cancel("export", "running"));
        drop(guard);
        assert!(!registry.cancel("export", "running"));
    }

    #[tokio::test]
    async fn cancellation_before_registration_prevents_starting_work() {
        let registry = TableQueryRegistry::default();
        registry.cancel("connection", "execution");
        let guard = registry.register("connection", Some("execution")).unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let result = guard
            .cancellation
            .run(async {
                started.store(true, Ordering::SeqCst);
                Ok(())
            })
            .await;
        assert!(result.is_err());
        assert!(!started.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn cancellation_drops_work_waiting_for_a_connection() {
        let registry = TableQueryRegistry::default();
        let guard = registry.register("connection", Some("execution")).unwrap();
        let wait = guard
            .cancellation
            .run(std::future::pending::<Result<(), String>>());
        let cancel = async {
            tokio::task::yield_now().await;
            registry.cancel("connection", "execution");
        };
        let result = tokio::time::timeout(Duration::from_millis(100), async {
            tokio::join!(wait, cancel).0
        })
        .await;
        assert!(matches!(result, Ok(Err(_))));
    }

    #[test]
    fn cancellation_is_scoped_to_connection_and_execution() {
        let registry = TableQueryRegistry::default();
        let first = registry.register("a", Some("same")).unwrap();
        let other_connection = registry.register("b", Some("same")).unwrap();
        let other_execution = registry.register("a", Some("next")).unwrap();
        assert!(registry.cancel("a", "same"));
        assert!(first.cancellation.is_cancelled());
        assert!(!other_connection.cancellation.is_cancelled());
        assert!(!other_execution.cancellation.is_cancelled());
    }

    #[test]
    fn finished_execution_cannot_cancel_a_later_query() {
        let registry = TableQueryRegistry::default();
        drop(registry.register("connection", Some("old")).unwrap());
        let newer = registry.register("connection", Some("new")).unwrap();
        assert!(!registry.cancel("connection", "old"));
        assert!(!newer.cancellation.is_cancelled());
        assert!(registry.register("connection", Some("old")).is_err());
    }

    #[test]
    fn duplicate_running_execution_is_rejected() {
        let registry = TableQueryRegistry::default();
        let _guard = registry.register("connection", Some("execution")).unwrap();
        assert!(registry.register("connection", Some("execution")).is_err());
    }
}
