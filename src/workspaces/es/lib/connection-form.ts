import type {
  EsConnectionInput_Deserialize as EsConnectionInput,
  EsSshProfileInput_Deserialize as EsSshProfileInput,
} from "../../../ipc/bindings";
import {
  secretDraft,
  secretInput,
  type SecretDraft,
} from "../../../components/connection-editor/secretDraft";
import type {
  ConnectionFormValues,
  ConnectionProfile,
  SshProfile,
  SshProfileFormValues,
} from "../types/connections";
import { stableStringify } from "./utils";

export type ConnectionEditorMode = "idle" | "create" | "edit";

export type ConnectionEditorLeaveReason = "cancel" | "switch-editor" | "open-console";

export const defaultConnectionForm: ConnectionFormValues = {
  name: "",
  baseUrl: "",
  authType: "basic",
  username: "",
  secrets: { basic: secretDraft(), apiKey: secretDraft(), bearer: secretDraft() },
  tlsMode: "default",
  tlsCaPath: "",
  tlsFingerprint: "",
  environment: "dev",
  readonly: false,
  allowInsecureProductionTls: false,
  sshProfileId: "",
};

export const defaultSshForm: SshProfileFormValues = {
  name: "",
  sshHost: "",
  sshPort: "22",
  sshUsername: "",
  sshAuthMethod: "password",
  sshPrivateKeyPath: "",
  sshSecrets: { password: secretDraft(), privateKey: secretDraft() },
};

/** 已保存的凭据只属于当前的认证方式，更换方式后需要重新输入。 */
export function connectionToForm(connection: ConnectionProfile): ConnectionFormValues {
  return {
    name: connection.name,
    baseUrl: connection.baseUrl,
    authType: connection.auth.type,
    username: connection.username,
    secrets: { ...defaultConnectionForm.secrets, [connection.auth.type]: secretDraft(connection.secret) },
    tlsMode: connection.tls.mode,
    tlsCaPath: connection.tls.caPath ?? "",
    tlsFingerprint: connection.tls.fingerprint ?? "",
    environment: connection.environment,
    readonly: connection.readonly,
    allowInsecureProductionTls: false,
    sshProfileId: connection.sshProfileId ?? "",
  };
}

export function formToConnectionInput(values: ConnectionFormValues, id?: string): EsConnectionInput {
  return {
    id,
    name: values.name,
    baseUrl: values.baseUrl,
    username: values.username,
    authType: values.authType,
    tls: { mode: values.tlsMode, caPath: values.tlsCaPath, fingerprint: values.tlsFingerprint },
    environment: values.environment,
    readonly: values.readonly,
    sshProfileId: values.sshProfileId.trim() || null,
    secret: secretInput(values.secrets[values.authType]),
    allowInsecureProductionTls: values.allowInsecureProductionTls,
  };
}

/** 按已保存的设置和凭据测试连接。 */
export function savedConnectionInput(connection: ConnectionProfile): EsConnectionInput {
  return {
    id: connection.id,
    name: connection.name,
    baseUrl: connection.baseUrl,
    username: connection.username,
    authType: connection.auth.type,
    tls: connection.tls,
    environment: connection.environment,
    readonly: connection.readonly,
    sshProfileId: connection.sshProfileId,
    secret: { action: "keep" },
    // 设置在保存时已经确认过。
    allowInsecureProductionTls: true,
  };
}

export function sshProfileToForm(profile: SshProfile): SshProfileFormValues {
  const { tunnel } = profile;
  return {
    name: profile.name,
    sshHost: tunnel.host,
    sshPort: String(tunnel.port),
    sshUsername: tunnel.username,
    sshAuthMethod: tunnel.authMethod,
    sshPrivateKeyPath: tunnel.privateKeyPath,
    sshSecrets: { ...defaultSshForm.sshSecrets, [tunnel.authMethod]: secretDraft(profile.secret) },
  };
}

export function formToSshProfileInput(values: SshProfileFormValues, id?: string): EsSshProfileInput {
  const port = Number(values.sshPort.trim());
  if (!Number.isInteger(port) || port <= 0 || port > 65535) {
    throw new Error("SSH 端口必须是 1 到 65535 之间的整数。");
  }
  return {
    id,
    name: values.name,
    host: values.sshHost,
    port,
    username: values.sshUsername,
    authMethod: values.sshAuthMethod,
    privateKeyPath: values.sshPrivateKeyPath,
    secret: secretInput(values.sshSecrets[values.sshAuthMethod]),
  };
}

function hasSecret(draft: SecretDraft): boolean {
  return Boolean(draft.value.trim()) || draft.saved;
}

/** 新建连接必须填写凭据；编辑时可以清空，之后请求不携带认证信息。 */
export function isConnectionFormIncomplete(values: ConnectionFormValues, mode: ConnectionEditorMode): boolean {
  return (
    !values.baseUrl.trim() ||
    (values.authType === "basic" && !values.username.trim()) ||
    (mode === "create" && !hasSecret(values.secrets[values.authType])) ||
    (values.tlsMode === "caCertificate" && !values.tlsCaPath.trim()) ||
    (values.tlsMode === "certificateFingerprint" && !values.tlsFingerprint.trim())
  );
}

export function isSshFormIncomplete(values: SshProfileFormValues): boolean {
  const { password } = values.sshSecrets;
  return (
    !values.sshHost.trim() ||
    !values.sshPort.trim() ||
    !values.sshUsername.trim() ||
    (values.sshAuthMethod === "password"
      ? !hasSecret(password) || (password.saved && password.cleared)
      : !values.sshPrivateKeyPath.trim())
  );
}

export function isConnectionFormDirty(current: ConnectionFormValues, snapshot: ConnectionFormValues): boolean {
  return stableStringify(current) !== stableStringify(snapshot);
}

export function getConnectionEditorLeaveBehavior(options: {
  isDirty: boolean;
  savePending: boolean;
  reason: ConnectionEditorLeaveReason;
}): "block" | "confirm" | "allow" {
  if (options.reason === "open-console") {
    return "allow";
  }
  if (options.savePending) {
    return "block";
  }
  if (options.isDirty) {
    return "confirm";
  }
  return "allow";
}
