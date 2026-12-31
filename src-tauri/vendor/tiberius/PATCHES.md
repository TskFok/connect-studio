# Tiberius TLS 兼容回补

来源为 crates.io 官方 `tiberius 0.12.3`，保留原有 MIT / Apache-2.0 许可证。

- 下载地址：<https://crates.io/api/v1/crates/tiberius/0.12.3/download>
- 原始 crate SHA-256：`a1446cb4198848d1562301a3340424b4f425ef79f35ef9ee034769a9dd92c10d`
- `Cargo.toml.orig` 是未经修改的上游清单，供核对来源。
- 包含原始 `src/`、README、许可证；省略上游 Docker、示例和需要数据库的集成测试，仅保留库测试需要的开发依赖。

运行时代码仅修改 `src/client/tls_stream/rustls_tls_stream.rs`：

- 将 `tokio-rustls 0.24` 升至 `0.26.4`，根项目锁文件使用 `rustls 0.23.46` 和 `rustls-webpki 0.103.16`。
- 将 `rustls-native-certs 0.6` 升至 `0.8`，适配证书类型、证书读取和验证接口。
- 移除已停止维护的 `rustls-pemfile`（RUSTSEC-2025-0134），改用 `rustls` 自带的 `pki_types::pem` 解析 PEM；仍要求文件中恰好有一张证书，解析失败仍返回 `InvalidData`。
- 在本客户端显式选择 ring provider，不修改全局 provider，不依赖其他库启用的 AWS-LC feature。保持 TLS 1.2 / TLS 1.3 和现有 futures / Tokio 流适配。
- 系统根只接受成功解析的证书；没有可用根时返回错误，避免上游实现的 panic。

保持现有信任策略：默认使用系统根；指定 CA 时仅使用该 CA，保持 rustls 后端原有的实际行为；严格模式验证证书链、主机名和握手签名。显式 `trust_cert()` 继续跳过证书链和主机名检查，并保持上游 0.12.3 的 TLS 1.2 握手签名旁路；TLS 1.3 保留原有签名检查。`trust_cert()` 本来就是用户显式选择的不安全模式，这次升级没有扩大其使用范围，也没有将严格模式改为旁路。

2026-10-23 核对的官方 `tiberius 0.13.0` 已升级 TLS，但 `bb8-tiberius 0.16.0` 仍只接受 `tiberius ^0.12`；新版还将自定义 CA 改为追加到系统根。为保持现有 API 和信任范围，本次只回补 TLS。后续升级官方版本时应先处理连接池兼容性并明确评估 CA 策略，再移除此 patch。

参考：

- [Rustls 0.23 发布与 provider 迁移说明](https://github.com/rustls/rustls/releases/tag/v%2F0.23.0)
- [ServerCertVerifier 接口](https://docs.rs/rustls/0.23.46/rustls/client/danger/trait.ServerCertVerifier.html)
- [rustls-native-certs 证书加载 API](https://github.com/rustls/rustls-native-certs)
- [官方 Tiberius 0.13](https://docs.rs/crate/tiberius/0.13.0)
- [bb8-tiberius 0.16 清单](https://docs.rs/crate/bb8-tiberius/0.16.0/source/Cargo.toml)

新增 13 项 TLS 回归测试位于 `rustls_tls_tests.rs`，用内存双向流执行真实 TLS 握手，不连接数据库、不执行 SQL。覆盖正确和错误 CA、主机名、缺失和损坏的证书、严格模式的无效签名、显式信任行为、旧式 X.509 v1 自签证书、TLS 1.3 分片读写/flush/close、空系统根返回错误。测试夹具及私钥只用于测试，不得用于实际服务。

从仓库根目录运行：

```sh
CARGO_TARGET_DIR=/tmp/db-connect-tiberius-target cargo test --manifest-path src-tauri/vendor/tiberius/Cargo.toml --no-default-features --features rustls,tds73 --lib
CARGO_TARGET_DIR=/tmp/db-connect-tiberius-target cargo test --manifest-path src-tauri/vendor/tiberius/Cargo.toml --no-default-features --features native-tls,tds73 --lib
```

库测试会生成独立的本地 `Cargo.lock`，它不用于应用发布；应用始终使用 `src-tauri/Cargo.lock`。这里只覆盖 TLS 适配层，真实 SQL Server 的 TDS 协商和登录仍需要有服务端的集成环境验证。

## 注入应用构造的 rustls 配置

2026-12 起，应用在所有平台上都使用 `rustls` 特性（此前非 Apple 平台使用 `native-tls`），不再链接 OpenSSL。

源码差异：

- `src/client/config.rs`：`TrustConfig` 增加仅在 `rustls` 特性下存在的 `Custom(Arc<ClientConfig>)`，并新增 `Config::tls_client_config()`，覆盖此前的 `trust_cert` / `trust_cert_ca`。
- `src/client/tls_stream/rustls_tls_stream.rs`：`Custom` 时直接用该配置握手，服务端名称仍取自 `host`；其余分支保持不变。

应用的 `required`、`verify_ca`、`verify_identity` 模式通过该入口使用 `src/db_ws/db/tls.rs` 的统一策略，与 MySQL / PostgreSQL 一致：`verify_ca` 只校验证书链不校验主机名，自定义 CA 可为 PEM bundle 或单张 DER。`required_insecure` 仍走上游 `trust_cert()`，保留对旧版 SQL Server 弱密钥自签回退证书的兼容。

`native-tls` 特性下该变体不存在，上述 native-tls 测试命令不受影响。

## 流式读取批处理的全部结果

`src/client.rs` 新增 `Client::batch()`：与 `simple_query()` 一样发送批处理，但按顺序返回其中的每个结果集、每条语句的行数、出错位置和事务的开始与结束（`src/result.rs` 的 `BatchItem`）。`TokenDone` 为此增加 `reported_rows()` 和 `is_select()`。

上游的两种方式都不适合 SQL 编辑器：`execute()` 总是经过 `sp_executesql`，其中创建的临时表、`USE` 和 `SET` 在语句结束时失效，`BEGIN TRAN` 会报错误 266；`simple_query()` 不返回影响行数。

## 读取 CLR 类型的列

上游遇到 `geography`、`geometry`、`hierarchyid` 等 CLR 类型（TDS 的 UDT）的列时 panic，因此含有这些列的表无法整表读取。现在跳过列元数据中的类型名称，把值按二进制（`ColumnData::Binary`）返回，涉及 `src/tds/codec/` 下的 `type_info.rs`、`column_data/var_len.rs` 和 `token/token_col_metadata.rs`。类型名称没有保留，因此仍不能把这类列写回（批量写入）。`column_data.rs` 中的 `udt_decodes_as_binary` 覆盖元数据、分段的值和 NULL。

## 读取 sql_variant

上游遇到 `sql_variant` 时同样 panic，除了含有这种列的表，`SELECT SERVERPROPERTY(...)` 等返回 `sql_variant` 的查询也无法执行。新增的 `src/tds/codec/column_data/sql_variant.rs` 按每个值自带的基础类型返回对应的 `ColumnData`，NULL 返回 `ColumnData::String(None)`，格式不符时返回协议错误。为复用解码逻辑，从 `string.rs`、`guid.rs` 和 `numeric.rs` 中拆出了不读取长度前缀的函数，原有行为不变。仍不支持写回（批量写入）。

## 精确读取 money

上游把 `money` 和 `smallmoney` 转成 `f64`，最多只能保留约 16 位有效数字，`922337203685477.5807` 会变成 `922337203685477.6`。`src/tds/codec/column_data/money.rs` 现在返回 4 位小数的 `ColumnData::Numeric`，NULL 返回 `ColumnData::Numeric(None)`（包括 `token/token_col_metadata.rs` 中 NBCROW 的空值）；`sql_variant` 里的 `money` 复用同一个函数。因此不能再用 `f64` 读取这两种列，应使用 `Numeric`。`column_data.rs` 中的 `money_decodes_without_losing_digits` 覆盖最大、最小值、负数、NULL 和 `sql_variant`。
