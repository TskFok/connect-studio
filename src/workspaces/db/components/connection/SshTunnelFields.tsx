import { useCallback, useEffect, useRef, useState } from "react";
import {
  Alert,
  Button,
  Form,
  InputNumber,
  Modal,
  Select,
  Space,
  Typography,
  type FormInstance,
} from "antd";
import { ReloadOutlined, LinkOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { SafeInput, SafeInputPassword } from "../common/SafeInput";
import { FilePathInput } from "../common/FilePathInput";
import { listTerminalSshHosts } from "../../services/tauriCommands";
import type { TerminalSshHostSummary } from "../../types";
import { useDbWorkspaceContext } from "../../workspaceContext";

export interface SshTunnelFormValues {
  terminalSshConnectionId?: string;
  sshHost: string;
  sshPort: number;
  sshUsername: string;
  sshPassword?: string;
  sshKeyPath?: string;
}

interface SshTunnelFieldsProps {
  form: FormInstance<SshTunnelFormValues>;
  initialValues?: Partial<SshTunnelFormValues>;
}

interface KnownHostTarget {
  host: string;
  port: number;
}

function formatKnownHostTarget({ host, port }: KnownHostTarget): string {
  return `${host.includes(":") ? `[${host}]` : host}:${port}`;
}

export function SshTunnelFields({ form, initialValues }: SshTunnelFieldsProps) {
  const { onOpenTerminalSsh, terminalSshRefreshSeq } = useDbWorkspaceContext();
  const terminalSshId = Form.useWatch("terminalSshConnectionId", form) as
    | string
    | undefined;
  const sshHost = Form.useWatch("sshHost", form) as string | undefined;
  const sshPort = Form.useWatch("sshPort", form) as number | undefined;
  const usingTerminalHost = Boolean(terminalSshId && terminalSshId.trim().length > 0);

  const [terminalHosts, setTerminalHosts] = useState<TerminalSshHostSummary[]>([]);
  const [loadingTerminalHosts, setLoadingTerminalHosts] = useState(false);

  const terminalHostsLoadedRef = useRef(false);

  const loadTerminalHosts = useCallback(async () => {
    setLoadingTerminalHosts(true);
    try {
      const list = await listTerminalSshHosts();
      setTerminalHosts(Array.isArray(list) ? list : []);
      terminalHostsLoadedRef.current = true;
    } catch {
      setTerminalHosts([]);
    } finally {
      setLoadingTerminalHosts(false);
    }
  }, []);

  useEffect(() => {
    if (initialValues?.terminalSshConnectionId || terminalSshRefreshSeq > 0) {
      void loadTerminalHosts();
    }
  }, [
    loadTerminalHosts,
    initialValues?.terminalSshConnectionId,
    terminalSshRefreshSeq,
  ]);

  const handleSelectTerminalHost = (selectedId?: string) => {
    if (!selectedId) {
      form.setFieldsValue({ terminalSshConnectionId: undefined });
      return;
    }
    const target = terminalHosts.find((item) => item.id === selectedId);
    if (target) {
      form.setFieldsValue({
        terminalSshConnectionId: target.id,
        sshHost: target.host,
        sshPort: target.port,
        sshUsername: target.username,
        sshPassword: undefined,
        sshKeyPath: undefined,
      });
    } else {
      form.setFieldsValue({ terminalSshConnectionId: selectedId });
    }
  };

  const host = sshHost?.trim() ?? "";
  const validHost =
    host.length > 0 &&
    !host.startsWith("-") &&
    !Array.from(host).some(
      (char) =>
        /\s/.test(char) ||
        char.charCodeAt(0) < 32 ||
        (char.charCodeAt(0) >= 127 && char.charCodeAt(0) <= 159) ||
        "\\/,[]*?!|".includes(char)
    );
  const validTarget =
    validHost &&
    typeof sshPort === "number" &&
    Number.isInteger(sshPort) &&
    sshPort >= 1 &&
    sshPort <= 65535;
  const [clearTarget, setClearTarget] = useState<KnownHostTarget | null>(null);
  const [clearing, setClearing] = useState(false);
  const clearingRef = useRef(false);
  const [clearResult, setClearResult] = useState<{
    type: "success" | "info" | "error";
    message: string;
  } | null>(null);

  const handleClearKnownHost = async () => {
    if (!clearTarget || clearingRef.current) return;
    clearingRef.current = true;
    setClearing(true);
    setClearResult(null);
    const targetLabel = formatKnownHostTarget(clearTarget);
    try {
      const removed = await invoke<boolean>("clear_ssh_known_host", {
        host: clearTarget.host,
        port: clearTarget.port,
      });
      setClearResult({
        type: removed ? "success" : "info",
        message: removed
          ? `已清除 ${targetLabel} 的主机密钥缓存，下次连接将重新记录。`
          : `${targetLabel} 无主机密钥缓存记录，无需清理。`,
      });
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      setClearResult({
        type: "error",
        message: `清除 ${targetLabel} 的主机密钥缓存失败：${detail}`,
      });
    } finally {
      clearingRef.current = false;
      setClearing(false);
      setClearTarget(null);
    }
  };

  return (
    <Form
      id="ssh-configuration"
      form={form}
      layout="vertical"
      initialValues={initialValues ?? { sshPort: 22 }}
    >
      <div className="cs-conn-grid">
        <Form.Item
          name="terminalSshConnectionId"
          label="复用终端工作台 SSH 主机（可选）"
          className="cs-conn-span-full"
          extra={
            <Space size={8} style={{ marginTop: 4 }} wrap>
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                选择后将直接复用终端工作台加密保存的凭据与主机密钥信任库
              </Typography.Text>
              <Button
                type="link"
                size="small"
                icon={<ReloadOutlined />}
                loading={loadingTerminalHosts}
                onClick={() => void loadTerminalHosts()}
                style={{ padding: 0, height: "auto" }}
              >
                刷新主机列表
              </Button>
              {onOpenTerminalSsh && (
                <Button
                  type="link"
                  size="small"
                  icon={<LinkOutlined />}
                  onClick={onOpenTerminalSsh}
                  style={{ padding: 0, height: "auto" }}
                >
                  前往终端管理 SSH 主机
                </Button>
              )}
            </Space>
          }
        >
          <Select
            allowClear
            loading={loadingTerminalHosts}
            placeholder="留空则手动填写下方 SSH 连接信息"
            onOpenChange={(open) => {
              if (open && !terminalHostsLoadedRef.current && !loadingTerminalHosts) {
                void loadTerminalHosts();
              }
            }}
            onChange={handleSelectTerminalHost}
            options={terminalHosts.map((item) => ({
              value: item.id,
              label: `${item.name} (${item.username}@${item.host}:${item.port})`,
            }))}
          />
        </Form.Item>

        <div className="cs-conn-grid is-host-port cs-conn-span-full">
          <Form.Item
            name="sshHost"
            label="SSH 服务器"
            rules={[{ required: true, message: "请输入 SSH 服务器地址" }]}
          >
            <SafeInput
              placeholder="SSH 服务器 IP 或域名"
              disabled={usingTerminalHost}
            />
          </Form.Item>

          <Form.Item
            name="sshPort"
            label="SSH 端口"
            rules={[{ required: true, message: "请输入 SSH 端口" }]}
          >
            <InputNumber
              min={1}
              max={65535}
              style={{ width: "100%" }}
              placeholder="22"
              disabled={usingTerminalHost}
            />
          </Form.Item>
        </div>

        <Form.Item
          name="sshUsername"
          label="SSH 用户名"
          className={usingTerminalHost ? "cs-conn-span-full" : undefined}
          rules={[{ required: true, message: "请输入 SSH 用户名" }]}
        >
          <SafeInput
            placeholder="SSH 登录用户名"
            disabled={usingTerminalHost}
          />
        </Form.Item>

        {!usingTerminalHost && (
          <>
            <Form.Item name="sshPassword" label="SSH 密码">
              <SafeInputPassword placeholder="SSH 密码 (密码认证时填写)" />
            </Form.Item>

            <Form.Item
              name="sshKeyPath"
              label="SSH 私钥路径"
              className="cs-conn-span-full"
            >
              <FilePathInput
                placeholder="例如: /Users/you/.ssh/id_rsa"
                dialogTitle="选择 SSH 私钥文件"
                buttonLabel="选择 SSH 私钥文件"
              />
            </Form.Item>

            <Form.Item className="cs-conn-span-full" style={{ marginBottom: 0 }}>
              <Button
                disabled={!validTarget || clearing || clearTarget !== null}
                loading={clearing}
                onClick={() => {
                  if (validTarget && sshPort !== undefined && !clearingRef.current) {
                    setClearTarget({ host, port: sshPort });
                  }
                }}
              >
                清除主机密钥缓存
              </Button>
            </Form.Item>
          </>
        )}

        {clearResult && (
          <div className="cs-conn-span-full">
            <Alert
              type={clearResult.type}
              showIcon
              message={clearResult.message}
              style={{
                whiteSpace: "pre-wrap",
                overflowWrap: "anywhere",
                maxHeight: 240,
                overflowY: "auto",
              }}
            />
          </div>
        )}
      </div>
      <Modal
        title="清除主机密钥缓存"
        open={clearTarget !== null}
        okText="确认清除"
        cancelText="取消"
        confirmLoading={clearing}
        okButtonProps={{ danger: true, disabled: clearing }}
        cancelButtonProps={{ disabled: clearing, "aria-label": "取消清理" }}
        closable={!clearing}
        maskClosable={!clearing}
        keyboard={!clearing}
        onOk={() => void handleClearKnownHost()}
        onCancel={() => {
          if (!clearingRef.current) setClearTarget(null);
        }}
      >
        <p style={{ overflowWrap: "anywhere" }}>
          即将清除 {clearTarget ? formatKnownHostTarget(clearTarget) : ""}
          的主机密钥缓存。
        </p>
        <p>
          仅在确认服务器身份后清理；下次连接时将重新记录该服务器的主机密钥。
        </p>
        <p>仅清除本应用的缓存，不删除私钥或系统 known_hosts 文件。</p>
      </Modal>
    </Form>
  );
}
