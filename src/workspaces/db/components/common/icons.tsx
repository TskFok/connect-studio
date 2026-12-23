/**
 * 数据库工作台图标：统一使用 lucide（与终端、ES 工作台同一套图标）。
 *
 * 过渡期内 db 工作台的组件仍基于 antd，按钮、输入框、菜单等通过 `.anticon` 类名
 * 识别并排版图标，因此这里把 lucide 图标包进与 antd 图标相同的
 * `<span role="img" aria-label="…" class="anticon anticon-…">` 外壳：
 * - 尺寸随字号缩放（`1em`），`style={{ fontSize }}`、`style={{ color }}` 的用法不变；
 * - `aria-label` 沿用 antd 的图标名，既有的无障碍查询保持可用。
 *
 * 导出名保留 antd 的命名，使组件只需改动导入来源。组件迁出 antd 后，
 * 应直接从 `lucide-react` 导入图标，不再经过这一层。
 */
import type { HTMLAttributes } from "react";
import {
  AppWindow,
  ArrowLeftRight,
  ChevronDown,
  ChevronRight,
  CircleHelp,
  Code,
  Database,
  Expand,
  Eye,
  FileDiff,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  GripVertical,
  Link,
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
  Sun,
  Table,
  Trash2,
  Unplug,
  Zap,
} from "lucide-react";

export type DbIconProps = Omit<HTMLAttributes<HTMLSpanElement>, "children">;

function createDbIcon(Icon: LucideIcon, name: string) {
  function DbIcon({ className, ...rest }: DbIconProps) {
    return (
      <span
        role="img"
        aria-label={name}
        {...rest}
        className={["anticon", `anticon-${name}`, className]
          .filter(Boolean)
          .join(" ")}
      >
        <Icon size="1em" aria-hidden="true" focusable="false" />
      </span>
    );
  }
  DbIcon.displayName = `DbIcon(${name})`;
  return DbIcon;
}

export const ApiOutlined = createDbIcon(Plug, "api");
export const CloudServerOutlined = createDbIcon(Server, "cloud-server");
export const ClusterOutlined = createDbIcon(Network, "cluster");
export const CodeOutlined = createDbIcon(Code, "code");
export const DatabaseOutlined = createDbIcon(Database, "database");
export const DeleteOutlined = createDbIcon(Trash2, "delete");
export const DiffOutlined = createDbIcon(FileDiff, "diff");
export const DisconnectOutlined = createDbIcon(Unplug, "disconnect");
export const DownOutlined = createDbIcon(ChevronDown, "down");
export const EditOutlined = createDbIcon(Pencil, "edit");
export const ExpandOutlined = createDbIcon(Expand, "expand");
export const EyeOutlined = createDbIcon(Eye, "eye");
export const FileTextOutlined = createDbIcon(FileText, "file-text");
export const FolderAddOutlined = createDbIcon(FolderPlus, "folder-add");
export const FolderOpenOutlined = createDbIcon(FolderOpen, "folder-open");
export const FolderOutlined = createDbIcon(Folder, "folder");
export const HolderOutlined = createDbIcon(GripVertical, "holder");
export const LinkOutlined = createDbIcon(Link, "link");
export const MoonOutlined = createDbIcon(Moon, "moon");
export const PlusOutlined = createDbIcon(Plus, "plus");
export const QuestionCircleOutlined = createDbIcon(CircleHelp, "question-circle");
export const ReloadOutlined = createDbIcon(RotateCw, "reload");
export const RightOutlined = createDbIcon(ChevronRight, "right");
export const SaveOutlined = createDbIcon(Save, "save");
export const SearchOutlined = createDbIcon(Search, "search");
export const SunOutlined = createDbIcon(Sun, "sun");
export const SwapOutlined = createDbIcon(ArrowLeftRight, "swap");
export const SyncOutlined = createDbIcon(RefreshCw, "sync");
export const TableOutlined = createDbIcon(Table, "table");
export const ThunderboltOutlined = createDbIcon(Zap, "thunderbolt");
export const WindowsOutlined = createDbIcon(AppWindow, "windows");
