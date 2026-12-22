import { useState, type FormEvent, type ReactNode } from "react";
import { useFormField, type FormFieldProps } from "@/components/ui/form-field";
import { ChevronDownIcon } from "../connection-hub/ConnectionHub";

export function BackArrowIcon({ size = 15 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m15 18-6-6 6-6" />
    </svg>
  );
}

export function SpinnerIcon({ size = 14 }: { size?: number }) {
  return (
    <svg
      className="cs-conn-spin"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.1"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M21 12a9 9 0 1 1-6.219-8.56" />
    </svg>
  );
}

function BannerToneIcon({ tone }: { tone: "ok" | "danger" | "warn" | "info" }) {
  if (tone === "ok") {
    return (
      <svg
        className="cs-conn-banner-ic"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="9.5" />
        <path d="m8.5 12.5 2.4 2.4 4.8-5.1" />
      </svg>
    );
  }
  if (tone === "danger") {
    return (
      <svg
        className="cs-conn-banner-ic"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="9.5" />
        <path d="m15 9-6 6M9 9l6 6" />
      </svg>
    );
  }
  if (tone === "warn") {
    return (
      <svg
        className="cs-conn-banner-ic"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="M10.3 3.9 1.8 18.5A2 2 0 0 0 3.5 21.5h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z" />
        <path d="M12 9v4M12 17h.01" />
      </svg>
    );
  }
  return (
    <svg
      className="cs-conn-banner-ic"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="9.5" />
      <path d="M12 16v-4M12 8h.01" />
    </svg>
  );
}

export interface ConnectionEditorShellProps {
  emblem: string;
  emblemTone: "ssh" | "db" | "redis" | "es";
  mode: "create" | "edit";
  title: string;
  titleId?: string;
  subtitle?: ReactNode;
  onBack?: () => void;
  backDisabled?: boolean;
  backLabel?: string;
  headerExtra?: ReactNode;
  feedback?: ReactNode;
  footerLeft?: ReactNode;
  footerRight?: ReactNode;
  className?: string;
  bodyClassName?: string;
  footerClassName?: string;
  ariaLabelledBy?: string;
  onSubmit?: (event: FormEvent<HTMLFormElement>) => void;
  children: ReactNode;
}

export function ConnectionEditorShell({
  emblem,
  emblemTone,
  mode,
  title,
  titleId,
  subtitle,
  onBack,
  backDisabled = false,
  backLabel = "返回连接列表",
  headerExtra,
  feedback,
  footerLeft,
  footerRight,
  className = "",
  bodyClassName = "",
  footerClassName = "",
  ariaLabelledBy,
  onSubmit,
  children,
}: ConnectionEditorShellProps) {
  const hasFooter = Boolean(feedback || footerLeft || footerRight);
  const bodyAndFooter = (
    <>
      <div
        className={`cs-conn-editor-body${bodyClassName ? ` ${bodyClassName}` : ""}`}
      >
        <div className="cs-conn-editor-inner">{children}</div>
      </div>

      {hasFooter ? (
        <div
          className={`cs-conn-editor-foot${footerClassName ? ` ${footerClassName}` : ""}`}
        >
          {feedback ? (
            <div className="cs-conn-editor-feedback">{feedback}</div>
          ) : null}
          {footerLeft || footerRight ? (
            <div className="cs-conn-editor-foot-inner">
              {footerLeft ? (
                <div className="cs-conn-editor-foot-left">{footerLeft}</div>
              ) : null}
              {footerRight ? (
                <div className="cs-conn-editor-foot-right">{footerRight}</div>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </>
  );

  return (
    <section
      className={`cs-conn-editor${className ? ` ${className}` : ""}`}
      aria-labelledby={ariaLabelledBy ?? titleId}
    >
      <header className="cs-conn-editor-head">
        <div className="cs-conn-editor-head-left">
          {onBack ? (
            <button
              type="button"
              className="cs-conn-editor-back"
              aria-label={backLabel}
              title={backLabel}
              disabled={backDisabled}
              onClick={onBack}
            >
              <BackArrowIcon />
            </button>
          ) : null}
          <div className={`cs-conn-emblem is-${emblemTone}`} aria-hidden="true">
            {emblem}
          </div>
          <div className="cs-conn-editor-title-wrap">
            <div className="cs-conn-editor-title-row">
              <h2 id={titleId} className="cs-conn-editor-title">
                {title}
              </h2>
              <span
                className={`cs-conn-editor-badge ${mode === "edit" ? "is-edit" : "is-create"}`}
              >
                {mode === "edit" ? "编辑模式" : "新建模式"}
              </span>
            </div>
            {subtitle ? <p className="cs-conn-editor-sub">{subtitle}</p> : null}
          </div>
        </div>
        {headerExtra ? (
          <div className="cs-conn-editor-head-extra">{headerExtra}</div>
        ) : null}
      </header>

      {onSubmit ? (
        <form className="cs-conn-editor-form" onSubmit={onSubmit}>
          {bodyAndFooter}
        </form>
      ) : (
        bodyAndFooter
      )}
    </section>
  );
}

export interface ConnectionEditorSectionProps {
  title?: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  id?: string;
  ariaLabel?: string;
  className?: string;
  bodyClassName?: string;
  collapsible?: boolean;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  showBody?: boolean;
  children?: ReactNode;
}

export function ConnectionEditorSection({
  title,
  description,
  action,
  id,
  ariaLabel,
  className = "",
  bodyClassName = "",
  collapsible = false,
  defaultOpen = true,
  open,
  onOpenChange,
  showBody = true,
  children,
}: ConnectionEditorSectionProps) {
  const [uncontrolledOpen, setUncontrolledOpen] = useState(defaultOpen);
  const isOpen = collapsible ? (open ?? uncontrolledOpen) : showBody;

  const handleToggle = () => {
    const next = !isOpen;
    if (open === undefined) {
      setUncontrolledOpen(next);
    }
    onOpenChange?.(next);
  };

  const hasHeader = Boolean(title || description || action);

  return (
    <section
      id={id}
      aria-label={ariaLabel}
      className={`cs-conn-sec${className ? ` ${className}` : ""}`}
    >
      {collapsible && title ? (
        <button
          type="button"
          className={`cs-conn-sec-collapse-btn${isOpen ? " is-open" : ""}`}
          aria-expanded={isOpen}
          onClick={handleToggle}
        >
          <div className="cs-conn-sec-title-wrap">
            <h3 className="cs-conn-sec-title">{title}</h3>
            {description ? (
              <p className="cs-conn-sec-desc">{description}</p>
            ) : null}
          </div>
          <ChevronDownIcon className="cs-conn-sec-collapse-chev" />
        </button>
      ) : hasHeader ? (
        <div className={`cs-conn-sec-head${isOpen && children ? " is-divided" : ""}`}>
          <div className="cs-conn-sec-title-wrap">
            {title ? <h3 className="cs-conn-sec-title">{title}</h3> : null}
            {description ? (
              <p className="cs-conn-sec-desc">{description}</p>
            ) : null}
          </div>
          {action ? <div className="cs-conn-sec-action">{action}</div> : null}
        </div>
      ) : null}

      {isOpen && children ? (
        <div
          className={`cs-conn-sec-body${bodyClassName ? ` ${bodyClassName}` : ""}`}
        >
          {children}
        </div>
      ) : null}
    </section>
  );
}

export interface ConnectionEditorBannerProps {
  tone: "ok" | "danger" | "warn" | "info";
  message: ReactNode;
  onClose?: () => void;
  role?: "status" | "alert";
  scrollable?: boolean;
}

export function ConnectionEditorBanner({
  tone,
  message,
  onClose,
  role,
  scrollable = true,
}: ConnectionEditorBannerProps) {
  const resolvedRole = role ?? (tone === "danger" ? "alert" : "status");
  return (
    <div className={`cs-conn-banner is-${tone}`} role={resolvedRole}>
      <BannerToneIcon tone={tone} />
      <div
        className="cs-conn-banner-body"
        style={
          scrollable
            ? {
                whiteSpace: "pre-wrap",
                overflowWrap: "anywhere",
                maxHeight: "min(240px, 30vh)",
                overflowY: "auto",
              }
            : undefined
        }
      >
        {message}
      </div>
      {onClose ? (
        <button
          type="button"
          className="cs-conn-banner-close"
          aria-label="关闭提示"
          onClick={onClose}
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>
      ) : null}
    </div>
  );
}

/** 单个表单项，沿用连接编辑器自己的外观。 */
export function ConnectionEditorField({
  label,
  required = false,
  hint,
  error,
  className = "",
  children,
}: FormFieldProps) {
  const { control, hintId, errorId } = useFormField({ required, hint, error });

  return (
    <div className={`cs-conn-field${className ? ` ${className}` : ""}`}>
      <label
        htmlFor={control.id}
        className={`cs-conn-field-label${required ? " is-required" : ""}`}
      >
        {label}
      </label>
      {children(control)}
      {error ? (
        <p id={errorId} role="alert" className="cs-conn-error">
          {error}
        </p>
      ) : null}
      {hint ? (
        <div id={hintId} className="cs-conn-hint">
          {hint}
        </div>
      ) : null}
    </div>
  );
}

export interface SegmentedOption<T extends string> {
  value: T;
  label: ReactNode;
  disabled?: boolean;
}

export function ConnectionEditorSegmented<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  disabled = false,
}: {
  options: Array<SegmentedOption<T>>;
  value: T;
  onChange: (value: T) => void;
  ariaLabel?: string;
  disabled?: boolean;
}) {
  return (
    <div className="cs-conn-seg" role="group" aria-label={ariaLabel}>
      {options.map((option) => {
        const active = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            className={active ? "is-on" : undefined}
            aria-pressed={active}
            disabled={disabled || option.disabled}
            onClick={() => onChange(option.value)}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}
