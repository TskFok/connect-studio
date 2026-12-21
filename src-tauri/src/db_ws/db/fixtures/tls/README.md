# 数据库共享 TLS 测试夹具

所有证书、密钥均为 `db_ws/db/tls.rs` 回归测试专门生成，绝非生产凭据，有效期约 100 年。根私钥在临时目录中签发后即删除，仓库不包含任何 CA 私钥。测试只通过进程内双向流握手，不监听端口、不连接数据库。

- `ca.pem`：测试根证书（P-256）。
- `other-ca.pem`：无关根证书，用于验证错误 CA 被拒绝。
- `server-cert.pem` / `server-key.pem`：由 `ca.pem` 签发的服务端证书及 PKCS#8 私钥，SAN 为 `db-connect.test`。
- `client-pbes2.p12`：由 `ca.pem` 签发的客户端证书与私钥，OpenSSL 3+ 默认的 PBES2 / AES-256-CBC 加密，密码 `fixture-pass`。
- `client-3des.p12`：同一客户端证书，旧式 `pbeWithSHA1And3-KeyTripleDES-CBC` 加密与 SHA-1 MAC，密码 `fixture-pass`。
- `legacy-v1.der` / `legacy-key.der`：X.509 v1 自签证书（无 version 与扩展字段）及其 PKCS#8 RSA 私钥，模拟 MySQL 5.7 等旧服务端自动生成的证书。私钥与 `vendor/tiberius/test-fixtures/tls/server-key.der` 相同，同样仅用于测试。
