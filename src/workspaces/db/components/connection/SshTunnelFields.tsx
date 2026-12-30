import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  ConnectionEditorBanner,
  ConnectionEditorField,
  SpinnerIcon,
} from "../../../../components/connection-editor/ConnectionEditor";
import { commands } from "../../../../ipc/bindings";
import { terminalSshHostsErrorMessage } from "../../../../services/terminalSshHosts";
import { Link, RotateCw } from "lucide-react";
import { FilePathInput } from "../common/FilePathInput";
import { SecretField } from "../../../../components/connection-editor/SecretField";
import { listTerminalSshHosts } from "../../services/tauriCommands";
import type { TerminalSshHostSummary } from "../../types";
import { useDbWorkspaceContext } from "../../workspaceContext";
import { bindTextField, type FormErrors } from "../../utils/formState";
import { parsePort, type SshTunnelFormValues } from "./connectionFormState";

/** Radix Select 不允许空字符串选项，用它代表“不复用终端主机”。 */
const MANUAL_HOST = "manual";

interface SshTunnelFieldsProps {
  values: SshTunnelFormValues;
  errors: FormErrors<SshTunnelFormValues>;
  onChange: (patch: Partial<SshTunnelFormValues>) => void;
}

interface KnownHostTarget {
  host: string;
  port: number;
}

function formatKnownHostTarget({ host, port }: KnownHostTarget): string {
  return `${host.includes(":") ? `[${host}]` : host}:${port}`;
}

function parseKnownHostTarget(
  values: SshTunnelFormValues
): KnownHostTarget | null {
  const host = values.sshHost.trim();
  const port = parsePort(values.sshPort);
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
  return validHost && port !== null ? { host, port } : null;
}

export function SshTunnelFields({
  values,
  errors,
  onChange,
}: SshTunnelFieldsProps) {
  const { onOpenTerminalSsh, terminalSshRefreshSeq } = useDbWorkspaceContext();
  const terminalSshId = values.terminalSshConnectionId;
  const usingTerminalHost = Boolean(terminalSshId);

  const [terminalHosts, setTerminalHosts] = useState<TerminalSshHostSummary[]>(
    []
  );
  const [loadingTerminalHosts, setLoadingTerminalHosts] = useState(false);
  const [terminalHostsError, setTerminalHostsError] = useState<string | null>(
    null
  );
  const terminalHostsLoadedRef = useRef(false);
  const [startedWithTerminalHost] = useState(usingTerminalHost);

  const loadTerminalHosts = useCallback(async () => {
    setLoadingTerminalHosts(true);
    try {
      const list = await listTerminalSshHosts();
      setTerminalHosts(Array.isArray(list) ? list : []);
      setTerminalHostsError(null);
      terminalHostsLoadedRef.current = true;
    } catch (error) {
      setTerminalHostsError(terminalSshHostsErrorMessage(error));
    } finally {
      setLoadingTerminalHosts(false);
    }
  }, []);

  useEffect(() => {
    if (startedWithTerminalHost || terminalSshRefreshSeq > 0) {
      void loadTerminalHosts();
    }
  }, [loadTerminalHosts, startedWithTerminalHost, terminalSshRefreshSeq]);

  const handleSelectTerminalHost = (selectedId: string) => {
    if (selectedId === MANUAL_HOST) {
      onChange({ terminalSshConnectionId: "" });
      return;
    }
    const target = terminalHosts.find((item) => item.id === selectedId);
    if (!target) return;
    onChange({
      terminalSshConnectionId: target.id,
      sshHost: target.host,
      sshPort: String(target.port),
      sshUsername: target.username,
      // 原密码属于原来的主机；改回手动填写时，表单会显示为清空，可由用户撤销。
      sshPassword: { ...values.sshPassword, cleared: true, value: "" },
      sshKeyPath: "",
    });
  };

  const target = parseKnownHostTarget(values);
  const [clearTarget, setClearTarget] = useState<KnownHostTarget | null>(null);
  const [clearing, setClearing] = useState(false);
  const clearingRef = useRef(false);
  const [clearResult, setClearResult] = useState<{
    tone: "ok" | "info" | "danger";
    message: string;
  } | null>(null);

  const handleClearKnownHost = async () => {
    if (!clearTarget || clearingRef.current) return;
    clearingRef.current = true;
    setClearing(true);
    setClearResult(null);
    const targetLabel = formatKnownHostTarget(clearTarget);
    try {
      const removed = await commands.clearSshKnownHost(
        clearTarget.host,
        clearTarget.port
      );
      setClearResult({
        tone: removed ? "ok" : "info",
        message: removed
          ? `已清除 ${targetLabel} 的主机密钥缓存，下次连接将重新记录。`
          : `${targetLabel} 无主机密钥缓存记录，无需清理。`,
      });
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      setClearResult({
        tone: "danger",
        message: `清除 ${targetLabel} 的主机密钥缓存失败：${detail}`,
      });
    } finally {
      clearingRef.current = false;
      setClearing(false);
      setClearTarget(null);
    }
  };

  return (
    <div id="ssh-configuration" className="cs-conn-grid">
      <div className="cs-conn-span-full flex flex-col gap-1">
        <ConnectionEditorField
          label="复用终端工作台 SSH 主机（可选）"
          hint="选择后将直接复用终端工作台加密保存的凭据与主机密钥信任库"
        >
          {(control) => (
            <Select
              value={terminalSshId || MANUAL_HOST}
              onValueChange={handleSelectTerminalHost}
              onOpenChange={(open) => {
                if (
                  open &&
                  !terminalHostsLoadedRef.current &&
                  !loadingTerminalHosts
                ) {
                  void loadTerminalHosts();
                }
              }}
            >
              <SelectTrigger {...control}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={MANUAL_HOST}>
                  不复用，手动填写下方 SSH 连接信息
                </SelectItem>
                {/* 列表未加载或主机已被删除时，仍显示连接里保存的主机。 */}
                {usingTerminalHost &&
                !terminalHosts.some((item) => item.id === terminalSshId) ? (
                  <SelectItem value={terminalSshId}>
                    {`${values.sshUsername}@${values.sshHost}:${values.sshPort}`}
                  </SelectItem>
                ) : null}
                {terminalHosts.map((item) => (
                  <SelectItem key={item.id} value={item.id}>
                    {`${item.name} (${item.username}@${item.host}:${item.port})`}
                  </SelectItem>
                ))}
                {terminalHosts.length === 0 ? (
                  <div className="py-1.5 pl-8 pr-2 text-xs text-muted-foreground">
                    {loadingTerminalHosts
                      ? "正在加载终端 SSH 主机…"
                      : terminalHostsError
                        ? "无法读取终端 SSH 主机"
                        : "没有可复用的终端 SSH 主机"}
                  </div>
                ) : null}
              </SelectContent>
            </Select>
          )}
        </ConnectionEditorField>
        {terminalHostsError ? (
          <ConnectionEditorBanner
            tone="warn"
            message={`${terminalHostsError}${usingTerminalHost ? "当前绑定的 SSH 主机会保留。" : ""}`}
          />
        ) : null}
        <div className="flex flex-wrap gap-3">
          <Button
            variant="link"
            size="compact-sm"
            className="px-0"
            disabled={loadingTerminalHosts}
            onClick={() => void loadTerminalHosts()}
          >
            {loadingTerminalHosts ? <SpinnerIcon /> : <RotateCw />}
            刷新主机列表
          </Button>
          {onOpenTerminalSsh ? (
            <Button
              variant="link"
              size="compact-sm"
              className="px-0"
              onClick={onOpenTerminalSsh}
            >
              <Link />
              前往终端管理 SSH 主机
            </Button>
          ) : null}
        </div>
      </div>

      <div className="cs-conn-grid is-host-port cs-conn-span-full">
        <ConnectionEditorField
          label="SSH 服务器"
          required
          error={errors.sshHost}
        >
          {(control) => (
            <Input
              {...control}
              {...bindTextField(values, "sshHost", onChange)}
              placeholder="SSH 服务器 IP 或域名"
              disabled={usingTerminalHost}
            />
          )}
        </ConnectionEditorField>

        <ConnectionEditorField label="SSH 端口" required error={errors.sshPort}>
          {(control) => (
            <Input
              {...control}
              {...bindTextField(values, "sshPort", onChange)}
              type="number"
              min={1}
              max={65535}
              placeholder="22"
              disabled={usingTerminalHost}
            />
          )}
        </ConnectionEditorField>
      </div>

      <ConnectionEditorField
        label="SSH 用户名"
        required
        error={errors.sshUsername}
        className={usingTerminalHost ? "cs-conn-span-full" : undefined}
      >
        {(control) => (
          <Input
            {...control}
            {...bindTextField(values, "sshUsername", onChange)}
            placeholder="SSH 登录用户名"
            disabled={usingTerminalHost}
          />
        )}
      </ConnectionEditorField>

      {!usingTerminalHost ? (
        <>
          <SecretField
            label="SSH 密码"
            clearLabel="清空已保存的 SSH 密码"
            placeholder="SSH 密码 (密码认证时填写)"
            draft={values.sshPassword}
            onChange={(sshPassword) => onChange({ sshPassword })}
          />

          <ConnectionEditorField
            label="SSH 私钥路径"
            className="cs-conn-span-full"
          >
            {(control) => (
              <FilePathInput
                {...control}
                value={values.sshKeyPath}
                onChange={(sshKeyPath) => onChange({ sshKeyPath })}
                placeholder="例如: /Users/you/.ssh/id_rsa"
                dialogTitle="选择 SSH 私钥文件"
              />
            )}
          </ConnectionEditorField>

          <div className="cs-conn-span-full">
            <button
              type="button"
              className="cs-conn-btn"
              disabled={!target || clearing || clearTarget !== null}
              onClick={() => setClearTarget(target)}
            >
              {clearing ? <SpinnerIcon /> : null}
              <span>清除主机密钥缓存</span>
            </button>
          </div>
        </>
      ) : null}

      {clearResult ? (
        <div className="cs-conn-span-full">
          <ConnectionEditorBanner
            role="alert"
            tone={clearResult.tone}
            message={clearResult.message}
          />
        </div>
      ) : null}

      <ConfirmDialog
        open={clearTarget !== null}
        title="清除主机密钥缓存"
        confirmLabel="确认清除"
        destructive
        busy={clearing}
        onConfirm={() => void handleClearKnownHost()}
        onCancel={() => setClearTarget(null)}
      >
        <p className="m-0">
          即将清除 {clearTarget ? formatKnownHostTarget(clearTarget) : ""}{" "}
          的主机密钥缓存。
        </p>
        <p className="m-0">
          仅在确认服务器身份后清理；下次连接时将重新记录该服务器的主机密钥。
        </p>
        <p className="m-0">
          仅清除本应用的缓存，不删除私钥或系统 known_hosts 文件。
        </p>
      </ConfirmDialog>
    </div>
  );
}
