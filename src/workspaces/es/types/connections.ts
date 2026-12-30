import type {
  ConnectionAuthType,
  ConnectionTlsMode,
  EsConnection_Deserialize as EsConnection,
  EsEnvironment,
  EsSshAuthMethod,
  EsSshProfile_Deserialize as EsSshProfile,
  SecretStatus,
} from "../../../ipc/bindings";
import type { SecretDraft } from "../../../components/connection-editor/secretDraft";

export type { ConnectionAuthType, ConnectionTlsMode };
export type SshAuthMethod = EsSshAuthMethod;
export type ConnectionEnvironment = EsEnvironment;

/** 连接定义由 Rust 保存；凭据不会传到前端，只有是否已保存。 */
export type ConnectionProfile = EsConnection & { secret?: SecretStatus };

export type SshProfile = EsSshProfile & {
  secret?: SecretStatus;
  /** 终端工作台的主机不由 ES 保存。 */
  source?: "terminal";
  terminalAuthType?: "password" | "key" | "key_password";
};

export type ConnectionFormValues = {
  name: string;
  baseUrl: string;
  authType: ConnectionAuthType;
  username: string;
  /** 各认证方式的凭据分别填写，切换方式时互不影响。 */
  secrets: Record<ConnectionAuthType, SecretDraft>;
  tlsMode: ConnectionTlsMode;
  tlsCaPath: string;
  tlsFingerprint: string;
  environment: ConnectionEnvironment;
  readonly: boolean;
  allowInsecureProductionTls: boolean;
  sshProfileId: string;
};

export type SshProfileFormValues = {
  name: string;
  sshHost: string;
  sshPort: string;
  sshUsername: string;
  sshAuthMethod: SshAuthMethod;
  sshPrivateKeyPath: string;
  /** 密码与私钥口令。 */
  sshSecrets: Record<SshAuthMethod, SecretDraft>;
};
