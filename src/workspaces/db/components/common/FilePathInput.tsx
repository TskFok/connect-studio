import { open, type DialogFilter } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { Input, type InputProps } from "@/components/ui/input";
import { SpinnerIcon } from "../../../../components/connection-editor/ConnectionEditor";
import { readSafeInputValue } from "../../../../utils/safeInput";
import { toast } from "../../utils/toast";

interface FilePathInputProps extends Omit<InputProps, "onChange" | "value"> {
  value: string;
  onChange: (value: string) => void;
  dialogTitle: string;
  filters?: DialogFilter[];
}

function getErrorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 可手动填写、也可通过系统对话框选择的文件路径。 */
export function FilePathInput({
  value,
  onChange,
  dialogTitle,
  filters,
  disabled,
  ...inputProps
}: FilePathInputProps) {
  const [selecting, setSelecting] = useState(false);

  const handleSelect = async () => {
    setSelecting(true);
    try {
      const chosen = await open({
        title: dialogTitle,
        multiple: false,
        directory: false,
        ...(filters ? { filters } : {}),
      });
      const path = Array.isArray(chosen) ? chosen[0] : chosen;
      if (typeof path === "string" && path) {
        onChange(path);
      }
    } catch (error) {
      toast.error(
        <span role="alert">
          {dialogTitle}失败：{getErrorMessage(error)}
        </span>
      );
    } finally {
      setSelecting(false);
    }
  };

  return (
    <div className="cs-conn-path-row">
      <Input
        {...inputProps}
        disabled={disabled}
        value={value}
        onChange={(event) => onChange(readSafeInputValue(event.target))}
      />
      <button
        type="button"
        className="cs-conn-btn"
        aria-label={dialogTitle}
        disabled={disabled || selecting}
        onClick={() => void handleSelect()}
      >
        {selecting ? <SpinnerIcon /> : null}
        <span>选择文件</span>
      </button>
    </div>
  );
}
