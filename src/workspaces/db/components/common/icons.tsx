/**
 * 数据库工作台图标：统一使用 lucide（与终端、ES 工作台同一套图标）。
 *
 * 过渡期内 db 工作台的组件仍基于 antd，按钮、输入框、菜单等通过 `.anticon` 类名
 * 识别并排版图标，因此这里把 lucide 图标包进与 antd 图标相同的
 * `<span role="img" aria-label="…" class="anticon anticon-…">` 外壳：
 * - 尺寸随字号缩放（`1em`），`style={{ fontSize }}`、`style={{ color }}` 的用法不变；
 * - `spin` 复用 antd 的 `.anticon-spin` 旋转动画；
 * - `aria-label` 沿用 antd 的图标名，既有的无障碍查询保持可用。
 *
 * 导出名保留 antd 的命名，使组件只需改动导入来源。组件迁出 antd 后，
 * 应直接从 `lucide-react` 导入图标，不再经过这一层。
 */
import type { CSSProperties, HTMLAttributes } from "react";
import {
  AppWindow,
  ArrowDown,
  ArrowLeftRight,
  ArrowUp,
  Ban,
  Calculator,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleHelp,
  CircleMinus,
  CircleX,
  Clock,
  Code,
  Copy,
  Database,
  Expand,
  Eye,
  FileDiff,
  FileOutput,
  FileSpreadsheet,
  FileText,
  Filter,
  Folder,
  FolderOpen,
  FolderPlus,
  GripVertical,
  Info,
  Link,
  LoaderCircle,
  type LucideIcon,
  Moon,
  Network,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  RotateCw,
  Save,
  Search,
  Server,
  Settings,
  SquareTerminal,
  Sun,
  Table,
  Trash2,
  TriangleAlert,
  Undo2,
  Unplug,
  Zap,
} from "lucide-react";

export interface DbIconProps
  extends Omit<HTMLAttributes<HTMLSpanElement>, "children"> {
  /** 持续旋转，常用于加载中状态。 */
  spin?: boolean;
  /** 旋转角度（度）。 */
  rotate?: number;
}

interface DbIconOptions {
  /** 默认旋转（如加载图标）。 */
  spin?: boolean;
}

function createDbIcon(Icon: LucideIcon, name: string, options: DbIconOptions = {}) {
  function DbIcon({
    spin = options.spin ?? false,
    rotate,
    className,
    style,
    ...rest
  }: DbIconProps) {
    const iconStyle: CSSProperties | undefined =
      rotate === undefined ? undefined : { transform: `rotate(${rotate}deg)` };
    return (
      <span
        role="img"
        aria-label={name}
        {...rest}
        className={["anticon", `anticon-${name}`, spin ? "anticon-spin" : null, className]
          .filter(Boolean)
          .join(" ")}
        style={style}
      >
        <Icon
          size="1em"
          aria-hidden="true"
          focusable="false"
          style={iconStyle}
        />
      </span>
    );
  }
  DbIcon.displayName = `DbIcon(${name})`;
  return DbIcon;
}

export const ApiOutlined = createDbIcon(Plug, "api");
export const ArrowDownOutlined = createDbIcon(ArrowDown, "arrow-down");
export const ArrowUpOutlined = createDbIcon(ArrowUp, "arrow-up");
export const CalculatorOutlined = createDbIcon(Calculator, "calculator");
export const CheckCircleOutlined = createDbIcon(CircleCheck, "check-circle");
export const CheckOutlined = createDbIcon(Check, "check");
export const ClockCircleOutlined = createDbIcon(Clock, "clock-circle");
export const CloseCircleOutlined = createDbIcon(CircleX, "close-circle");
export const CloudServerOutlined = createDbIcon(Server, "cloud-server");
export const ClusterOutlined = createDbIcon(Network, "cluster");
export const CodeOutlined = createDbIcon(Code, "code");
export const ConsoleSqlOutlined = createDbIcon(SquareTerminal, "console-sql");
export const CopyOutlined = createDbIcon(Copy, "copy");
export const DatabaseOutlined = createDbIcon(Database, "database");
export const DeleteOutlined = createDbIcon(Trash2, "delete");
export const DiffOutlined = createDbIcon(FileDiff, "diff");
export const DisconnectOutlined = createDbIcon(Unplug, "disconnect");
export const DownOutlined = createDbIcon(ChevronDown, "down");
export const EditOutlined = createDbIcon(Pencil, "edit");
export const ExclamationCircleOutlined = createDbIcon(CircleAlert, "exclamation-circle");
export const ExpandOutlined = createDbIcon(Expand, "expand");
export const ExportOutlined = createDbIcon(FileOutput, "export");
export const EyeOutlined = createDbIcon(Eye, "eye");
export const FileExcelOutlined = createDbIcon(FileSpreadsheet, "file-excel");
export const FileTextOutlined = createDbIcon(FileText, "file-text");
export const FilterOutlined = createDbIcon(Filter, "filter");
export const FolderAddOutlined = createDbIcon(FolderPlus, "folder-add");
export const FolderOpenOutlined = createDbIcon(FolderOpen, "folder-open");
export const FolderOutlined = createDbIcon(Folder, "folder");
export const HolderOutlined = createDbIcon(GripVertical, "holder");
export const InfoCircleOutlined = createDbIcon(Info, "info-circle");
export const LinkOutlined = createDbIcon(Link, "link");
export const LoadingOutlined = createDbIcon(LoaderCircle, "loading", { spin: true });
export const MinusCircleOutlined = createDbIcon(CircleMinus, "minus-circle");
export const MoonOutlined = createDbIcon(Moon, "moon");
export const PlusOutlined = createDbIcon(Plus, "plus");
export const QuestionCircleOutlined = createDbIcon(CircleHelp, "question-circle");
export const ReloadOutlined = createDbIcon(RotateCw, "reload");
export const RightOutlined = createDbIcon(ChevronRight, "right");
export const SaveOutlined = createDbIcon(Save, "save");
export const SearchOutlined = createDbIcon(Search, "search");
export const SettingOutlined = createDbIcon(Settings, "setting");
export const StopOutlined = createDbIcon(Ban, "stop");
export const SunOutlined = createDbIcon(Sun, "sun");
export const SwapOutlined = createDbIcon(ArrowLeftRight, "swap");
export const SyncOutlined = createDbIcon(RefreshCw, "sync");
export const TableOutlined = createDbIcon(Table, "table");
export const ThunderboltOutlined = createDbIcon(Zap, "thunderbolt");
export const UndoOutlined = createDbIcon(Undo2, "undo");
export const WarningOutlined = createDbIcon(TriangleAlert, "warning");
export const WindowsOutlined = createDbIcon(AppWindow, "windows");
