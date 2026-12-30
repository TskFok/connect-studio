import { describe, expect, it } from "vitest";
import { secretDraft, type SecretDraft } from "../../../../components/connection-editor/secretDraft";
import type { ConnectionProfile, SshProfile } from "../../types/connections";
import {
  connectionToForm,
  defaultConnectionForm,
  formToConnectionInput,
  formToSshProfileInput,
  getConnectionEditorLeaveBehavior,
  isConnectionFormDirty,
  isConnectionFormIncomplete,
  isSshFormIncomplete,
  sshProfileToForm,
} from "../connection-form";

const connection: ConnectionProfile = {
  id: "conn-1", name: "开发", baseUrl: "https://es.example.com:9200", username: "elastic",
  auth: { type: "basic" }, tls: { mode: "default" }, environment: "dev", readonly: true, insecureTls: false, sshProfileId: "ssh-1",
  createdAt: "", updatedAt: "", lastUsedAt: "", secret: "saved",
};

const sshProfile: SshProfile = {
  id: "ssh-1", name: "跳板机",
  tunnel: { host: "bastion.example.com", port: 2222, username: "ubuntu", authMethod: "privateKey", privateKeyPath: "/keys/id" },
  createdAt: "", updatedAt: "", lastVerifiedAt: "", hostKeyPolicy: "strict", trustedHostKeySha256: null, secret: "saved",
};

describe("isConnectionFormIncomplete", () => {
  it("新建时缺少地址或凭据视为不完整", () => {
    const values = { ...defaultConnectionForm, baseUrl: "https://es.example.com:9200", username: "elastic" };
    expect(isConnectionFormIncomplete(defaultConnectionForm, "create")).toBe(true);
    expect(isConnectionFormIncomplete(values, "create")).toBe(true);
    const basic = { ...secretDraft(), value: "secret" };
    expect(isConnectionFormIncomplete({ ...values, secrets: { ...values.secrets, basic } }, "create")).toBe(false);
    expect(isConnectionFormIncomplete({ ...values, authType: "apiKey", secrets: { ...values.secrets, basic } }, "create")).toBe(true);
  });

  it("编辑时可以保留或清空凭据", () => {
    const values = connectionToForm(connection);
    expect(isConnectionFormIncomplete(values, "edit")).toBe(false);
    const basic = { ...values.secrets.basic, cleared: true };
    expect(isConnectionFormIncomplete({ ...values, secrets: { ...values.secrets, basic } }, "edit")).toBe(false);
  });
});

describe("提交给 Rust 的凭据意图", () => {
  it("不改凭据时保留，输入新内容时替换，选择清空时清空", () => {
    const values = connectionToForm(connection);
    const submit = (basic: Partial<SecretDraft>) => formToConnectionInput(
      { ...values, secrets: { ...values.secrets, basic: { ...values.secrets.basic, ...basic } } }, "conn-1").secret;
    expect(submit({})).toEqual({ action: "keep" });
    expect(submit({ value: "new" })).toEqual({ action: "set", value: "new" });
    expect(submit({ cleared: true })).toEqual({ action: "clear" });
  });

  it("更换认证方式后不把旧凭据当作新方式的凭据，换回后仍可保留", () => {
    const values = connectionToForm(connection);
    expect(formToConnectionInput({ ...values, authType: "bearer" }, "conn-1").secret).toEqual({ action: "clear" });
    expect(formToConnectionInput({ ...values, authType: "basic" }, "conn-1").secret).toEqual({ action: "keep" });
    expect(formToSshProfileInput(sshProfileToForm(sshProfile), "ssh-1")).toMatchObject({
      id: "ssh-1", port: 2222, authMethod: "privateKey", privateKeyPath: "/keys/id", secret: { action: "keep" },
    });
  });
});

describe("isSshFormIncomplete", () => {
  it("密码认证必须有密码，私钥口令可以为空", () => {
    const values = { ...sshProfileToForm(sshProfile), sshAuthMethod: "password" as const };
    const withPassword = (password: Partial<SecretDraft>) => isSshFormIncomplete(
      { ...values, sshSecrets: { ...values.sshSecrets, password: { ...secretDraft(), ...password } } });
    expect(withPassword({})).toBe(true);
    expect(withPassword({ value: "secret" })).toBe(false);
    expect(withPassword({ saved: true })).toBe(false);
    expect(withPassword({ saved: true, cleared: true })).toBe(true);
    expect(isSshFormIncomplete({ ...values, sshAuthMethod: "privateKey" })).toBe(false);
  });
});

describe("isConnectionFormDirty", () => {
  it("任意字段变化即视为脏", () => {
    const snapshot = { ...defaultConnectionForm, name: "开发" };
    expect(isConnectionFormDirty(snapshot, snapshot)).toBe(false);
    expect(isConnectionFormDirty({ ...snapshot, name: "生产" }, snapshot)).toBe(true);
  });

  it("相同字段值但键顺序不同时不视为脏", () => {
    const snapshot = { ...defaultConnectionForm, name: "开发", sshProfileId: "ssh-1" };
    const reordered = Object.fromEntries(Object.entries(snapshot).reverse()) as typeof snapshot;
    expect(JSON.stringify(reordered) === JSON.stringify(snapshot)).toBe(false);
    expect(isConnectionFormDirty(reordered, snapshot)).toBe(false);
  });
});

describe("getConnectionEditorLeaveBehavior", () => {
  it("保存中禁止离开", () => {
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: true, savePending: true, reason: "cancel" }),
    ).toBe("block");
  });

  it("脏表单取消或切换编辑时先确认", () => {
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: true, savePending: false, reason: "cancel" }),
    ).toBe("confirm");
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: true, savePending: false, reason: "switch-editor" }),
    ).toBe("confirm");
  });

  it("单击进入 Console 不拦截", () => {
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: true, savePending: false, reason: "open-console" }),
    ).toBe("allow");
  });

  it("保存中单击连接仍进入 Console", () => {
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: true, savePending: true, reason: "open-console" }),
    ).toBe("allow");
  });

  it("表单未改动时允许取消", () => {
    expect(
      getConnectionEditorLeaveBehavior({ isDirty: false, savePending: false, reason: "cancel" }),
    ).toBe("allow");
  });
});
