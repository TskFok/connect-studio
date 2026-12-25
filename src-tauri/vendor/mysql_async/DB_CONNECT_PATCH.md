# mysql_async 0.37.0 本地补丁

来源：crates.io `mysql_async` 0.37.0，保留上游源码和双许可证。没有升级版本或增加运行时依赖。

原 crates.io 包校验和（来自修改前 Cargo.lock）：`3519e91b0d254ac1ffa495bc42053286cb2172ad7241d5b3b1b9f8a891f21ee2`。排除本机 registry 元数据及上游开发用 Cargo.lock，应用仍由项目自身 Cargo.lock 锁定依赖。

唯一源码差异：`src/conn/mod.rs` 增加 `Conn::disconnect_immediately(self)`，同步标记 disconnected 并取走底层流。池回收器继续维护计数，但不会复用或后台排空这个连接。

原因：原版 `disconnect()` 会先调用 `clean_dirty()`；跨结果集时 `routine()` 会将 disconnected 恢复为 false。第二个结果流停顿时，外层超时不能保证连接槽位释放。应用层无公开 socket 或强制关闭入口。不能通过扩池、增加 KILL SQL、修改私有布局或故意 panic 规避。

验证：`mysql_query_budget_error_discards_stalled_multi_result_connection` 用本机协议替身提供 100001 行及停顿的第二结果集；原版会因超时后槽位仍被占用而失败，补丁直接丢弃流后通过。

当前使用范围：SQL 编辑器的取消/错误清理（`db/mysql_query.rs::finish_mysql_execution`），以及 01 后续接入的表浏览失败/取消清理（`db/mysql_table_data.rs::finish_mysql_table_query`）与完整行结果读取失败清理（`db/mysql_table_data.rs::query_full_rows`）。预算超限也属于失败，整次返回错误并丢弃含未读结果的连接，不排空剩余大结果。

正常查询仍按原路径归还连接，原版 `disconnect()` 和会话初始化不变。表浏览取消仍经独立连接执行 `KILL CONNECTION`，随后直接丢弃原连接；SQL 编辑器取消使用独立连接执行 `KILL QUERY`，配合执行守卫完成清理；完整行回查的此调用点只覆盖结果读取/预算失败，不新增取消接口。

未来上游提供同等公开能力后，可移除此目录及 `[patch.crates-io]`，切回锁定的上游实现；移除前需同步核对上述全部调用点。

## 补丁二：注入应用构造的 rustls 配置

应用已从 `native-tls-tls` 切换到 `rustls-tls`，与 PostgreSQL / SQL Server 共用 `src/db_ws/db/tls.rs` 的证书校验策略。

源码差异：

- `src/opts/mod.rs`：`SslOpts` 增加 `with_rustls_client_config(Option<Arc<rustls::ClientConfig>>)`。配置以指针相等参与 `Eq` / `Hash`，保持 `SslOpts` 原有 trait。
- `src/io/tls/rustls_io.rs`：`build_tls_connector` 优先直接使用注入的配置；未注入时仍走上游原逻辑。

原因：上游 rustls 路径存在三处与应用语义冲突的行为。它通过 `ClientConfig::builder()` 依赖进程级默认 crypto provider。它默认信任内置 webpki 根而非系统信任库，自定义 CA 也只是追加到这些根上。它还靠错误文本包含 `NotValidForName` 来跳过主机名校验，而 rustls 0.23 的 `Display` 输出为 `certificate not valid for name ...`，导致 `verify_ca` 实际仍会校验主机名并失败。

注入配置后，`root_certs`、`client_identity`、`disable_built_in_roots`、`skip_domain_validation` 和 `accept_invalid_certs` 不再生效；`tls_hostname_override` 仍决定 SNI 与主机名校验使用的名称。

验证：`src/db_ws/db/tls_tests.rs` 覆盖共享配置的四种模式、CA bundle、PKCS#12 双向 TLS 与 X.509 v1 证书；`db_ws::db::connection` 的 `ssl_opts_*` 测试覆盖 MySQL 选项构造。
