import { Clock } from "lucide-react";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import {
  useSettingsStore,
  IDLE_TIMEOUT_OPTIONS,
} from "../../stores/settingsStore";

/**
 * 空闲超时断开设置，减少凭据驻留时间
 */
export function IdleTimeoutSetting() {
  const { idleTimeoutMinutes, setIdleTimeoutMinutes } = useSettingsStore();

  return (
    <TooltipProvider>
      <Select
        value={String(idleTimeoutMinutes)}
        onValueChange={(value) => setIdleTimeoutMinutes(Number(value))}
      >
        <Tooltip>
          <TooltipTrigger asChild>
            <SelectTrigger
              aria-label="空闲自动断开时间"
              className="h-[22px] w-[100px] gap-1 border-0 bg-transparent px-1.5 text-xs hover:bg-surface-muted"
            >
              <Clock className="h-3 w-3 shrink-0" aria-hidden="true" />
              <SelectValue />
            </SelectTrigger>
          </TooltipTrigger>
          <TooltipContent>
            长时间空闲后自动断开连接，减少凭据在内存中的驻留时间
          </TooltipContent>
        </Tooltip>
        <SelectContent>
          {IDLE_TIMEOUT_OPTIONS.map((option) => (
            <SelectItem
              key={option.value}
              value={String(option.value)}
              className="text-xs"
            >
              {option.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </TooltipProvider>
  );
}
