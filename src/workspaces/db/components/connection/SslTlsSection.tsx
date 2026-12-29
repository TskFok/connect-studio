import { Input } from "@/components/ui/input";
import { PasswordInput } from "@/components/ui/password-input";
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
  ConnectionEditorSection,
} from "../../../../components/connection-editor/ConnectionEditor";
import { FilePathInput } from "../common/FilePathInput";
import { bindTextField, type FormErrors } from "../../utils/formState";
import type { SslFormValues } from "./connectionFormState";

const SSL_MODE_OPTIONS = [
  { value: "required", label: "加密连接（系统信任库 + 校验主机名）" },
  {
    value: "verify_ca",
    label: "VERIFY_CA（自定义 CA PEM，不校验证书主机名）",
  },
  {
    value: "verify_identity",
    label: "VERIFY_IDENTITY（自定义 CA + 校验主机名）",
  },
  {
    value: "required_insecure",
    label: "加密但不校验证书（仅调试用，不安全）",
  },
];

interface SslTlsSectionProps {
  enabled: boolean;
  databaseBrand: string;
  /** 未启用时代替默认描述，说明该数据库此时的特殊行为。 */
  disabledDescription?: string;
  values: SslFormValues;
  errors: FormErrors<SslFormValues>;
  onEnabledChange: (enabled: boolean) => void;
  onChange: (patch: Partial<SslFormValues>) => void;
}

export function SslTlsSection({
  enabled,
  databaseBrand,
  disabledDescription,
  values,
  errors,
  onEnabledChange,
  onChange,
}: SslTlsSectionProps) {
  return (
    <ConnectionEditorSection
      title={enabled ? `SSL / TLS 配置（${databaseBrand}）` : "SSL / TLS 加密"}
      description={
        (!enabled && disabledDescription) ||
        "配置服务端证书校验模式与双向 TLS 客户端证书。"
      }
      showBody={enabled}
      action={
        <label className="cs-conn-check">
          <input
            type="checkbox"
            checked={enabled}
            aria-controls={enabled ? "ssl-configuration" : undefined}
            aria-expanded={enabled}
            onChange={(event) => onEnabledChange(event.target.checked)}
          />
          使用 SSL / TLS
        </label>
      }
    >
      <div id="ssl-configuration" className="cs-conn-grid">
        <ConnectionEditorField label="SSL 模式" className="cs-conn-span-full">
          {(control) => (
            <Select
              value={values.sslMode}
              onValueChange={(sslMode) => onChange({ sslMode })}
            >
              <SelectTrigger {...control}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {SSL_MODE_OPTIONS.map((option) => (
                  <SelectItem key={option.value} value={option.value}>
                    {option.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        </ConnectionEditorField>

        {values.sslMode === "required_insecure" ? (
          <div className="cs-conn-span-full">
            <ConnectionEditorBanner
              tone="warn"
              scrollable={false}
              message="当前模式不校验服务端证书，仅建议在可信内网调试。"
            />
          </div>
        ) : null}

        <ConnectionEditorField
          label="CA 证书路径（PEM）"
          className="cs-conn-span-full"
          error={errors.sslCaPath}
        >
          {(control) => (
            <FilePathInput
              {...control}
              value={values.sslCaPath}
              onChange={(sslCaPath) => onChange({ sslCaPath })}
              placeholder="/path/to/ca.pem（verify_ca / verify_identity 必填）"
              dialogTitle="选择 CA 证书文件"
              filters={[{ name: "PEM 证书", extensions: ["pem", "crt"] }]}
            />
          )}
        </ConnectionEditorField>

        <ConnectionEditorField
          label="客户端 PKCS#12 路径（可选）"
          className="cs-conn-span-full"
        >
          {(control) => (
            <FilePathInput
              {...control}
              value={values.sslPkcs12Path}
              onChange={(sslPkcs12Path) => onChange({ sslPkcs12Path })}
              placeholder="双向 TLS 时的 .p12 / .pfx 文件"
              dialogTitle="选择 PKCS#12 文件"
              filters={[{ name: "PKCS#12", extensions: ["p12", "pfx"] }]}
            />
          )}
        </ConnectionEditorField>

        <ConnectionEditorField label="PKCS#12 密码（可选）">
          {(control) => (
            <PasswordInput
              {...control}
              {...bindTextField(values, "sslPkcs12Password", onChange)}
              placeholder="若归档有密码请填写"
            />
          )}
        </ConnectionEditorField>

        <ConnectionEditorField label="TLS 校验主机名（可选）">
          {(control) => (
            <Input
              {...control}
              {...bindTextField(values, "sslTlsHostname", onChange)}
              placeholder="经 SSH 连接时填 RDS 等在证书上的主机名"
            />
          )}
        </ConnectionEditorField>
      </div>
    </ConnectionEditorSection>
  );
}
