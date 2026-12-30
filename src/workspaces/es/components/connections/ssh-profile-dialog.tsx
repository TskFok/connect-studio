import { FolderOpen, Loader2 } from "lucide-react";
import { pickSshPrivateKeyPath } from "../../lib/native-file-dialog";
import type { SshProfileFormValues } from "../../types/connections";
import { Button } from "@/components/ui/button";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { Input } from "@/components/ui/input";
import { SecretField } from "../../../../components/connection-editor/SecretField";

export type SshProfileDialogProps = {
  open: boolean;
  title: string;
  values: SshProfileFormValues;
  saving: boolean;
  incomplete: boolean;
  onClose: () => void;
  onChange: (next: SshProfileFormValues) => void;
  onSave: () => void;
};

export function SshProfileDialog({
  open,
  title,
  values,
  saving,
  incomplete,
  onClose,
  onChange,
  onSave,
}: SshProfileDialogProps) {
  function handleClose() {
    if (saving) {
      return;
    }
    onClose();
  }

  async function handlePickPrivateKey() {
    if (saving) {
      return;
    }
    const path = await pickSshPrivateKeyPath();
    if (path) {
      onChange({ ...values, sshPrivateKeyPath: path });
    }
  }

  return (
    <WorkspaceDialog
      open={open}
      title={title}
      description="这里只验证 SSH 主机本身是否可连通以及认证方式是否正确。保存成功后，ES 连接就可以复用这条已保存 SSH 通道。"
      onClose={handleClose}
      footer={
        <>
          <Button variant="outline" size="compact" onClick={handleClose} disabled={saving}>
            取消
          </Button>
          <Button size="compact" onClick={onSave} disabled={saving || incomplete}>
            {saving ? <Loader2 className="animate-spin" /> : null}
            验证并保存 SSH 通道
          </Button>
        </>
      }
    >
      <div className="grid gap-x-4 gap-y-5 sm:grid-cols-2">
        <label className="block sm:col-span-2">
          <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 通道名称</span>
          <Input
            size="compact"
            placeholder="例如 生产跳板机 / 测试堡垒机"
            value={values.name}
            onChange={(event) => onChange({ ...values, name: event.target.value })}
          />
        </label>

        <label className="block">
          <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 主机</span>
          <Input
            size="compact"
            placeholder="bastion.example.com"
            value={values.sshHost}
            onChange={(event) => onChange({ ...values, sshHost: event.target.value })}
          />
        </label>

        <label className="block">
          <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 端口</span>
          <Input
            size="compact"
            type="number"
            min="1"
            max="65535"
            placeholder="22"
            value={values.sshPort}
            onChange={(event) => onChange({ ...values, sshPort: event.target.value })}
          />
        </label>

        <label className="block sm:col-span-2">
          <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 用户名</span>
          <Input
            size="compact"
            placeholder="ubuntu / root / deploy"
            value={values.sshUsername}
            onChange={(event) => onChange({ ...values, sshUsername: event.target.value })}
          />
        </label>

        <div className="sm:col-span-2">
          <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 认证方式</span>
          <div className="flex flex-wrap gap-2">
            <Button
              variant={values.sshAuthMethod === "password" ? "default" : "outline"}
              size="compact"
              className="h-8 rounded-md px-3 text-xs"
              onClick={() => onChange({ ...values, sshAuthMethod: "password" })}
            >
              密码
            </Button>
            <Button
              variant={values.sshAuthMethod === "privateKey" ? "default" : "outline"}
              size="compact"
              className="h-8 rounded-md px-3 text-xs"
              onClick={() => onChange({ ...values, sshAuthMethod: "privateKey" })}
            >
              私钥
            </Button>
          </div>
        </div>

        {values.sshAuthMethod === "password" ? (
          <div className="sm:col-span-2">
            <SecretField
              key="password"
              label="SSH 密码"
              clearLabel="清空已保存的 SSH 密码"
              placeholder="请输入 SSH 密码"
              draft={values.sshSecrets.password}
              onChange={(password) => onChange({ ...values, sshSecrets: { ...values.sshSecrets, password } })}
            />
          </div>
        ) : (
          <>
            <div className="sm:col-span-2">
              <span className="mb-1.5 block text-xs font-medium text-foreground">SSH 私钥路径</span>
              <div className="flex gap-2">
                <Input
                  size="compact"
                  placeholder="~/.ssh/id_rsa"
                  value={values.sshPrivateKeyPath}
                  onChange={(event) => onChange({ ...values, sshPrivateKeyPath: event.target.value })}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="compact"
                  disabled={saving}
                  onClick={() => {
                    void handlePickPrivateKey();
                  }}
                >
                  <FolderOpen />
                  选择文件
                </Button>
              </div>
            </div>

            <div className="sm:col-span-2">
              <SecretField
                key="privateKey"
                label="私钥口令（可选）"
                clearLabel="清空已保存的私钥口令"
                placeholder="如果私钥有口令，请在这里填写"
                draft={values.sshSecrets.privateKey}
                onChange={(privateKey) => onChange({ ...values, sshSecrets: { ...values.sshSecrets, privateKey } })}
              />
            </div>
          </>
        )}
      </div>
    </WorkspaceDialog>
  );
}
