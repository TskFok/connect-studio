import { useMemo, useState, type RefObject } from "react";
import { CirclePlay, FolderOpen, Trash2 } from "lucide-react";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useSavedSqlStore } from "../../stores/savedSqlStore";
import {
  filterSavedSqlByConnectionKey,
  savedSqlConnectionKey,
} from "../../utils/savedSqlConnection";
import { IconButton } from "../common/IconButton";
import { SidebarListEmpty, SidebarListPopover } from "./SidebarListPopover";

export type SavedSqlDropdownProps =
  | {
      variant?: "sidebar";
      /** 面板左边缘对齐的元素（数据库树容器）。 */
      dropdownTreeEdgeRef?: RefObject<HTMLElement | null>;
    }
  | {
      /** 内嵌在 SQL 编辑器中：载入到当前编辑器，而不是新开标签。 */
      variant: "embedded";
      setEditorSql: (sql: string) => void;
      requestExecute: () => void;
    };

export function SavedSqlDropdown(props: SavedSqlDropdownProps) {
  const embedded = props.variant === "embedded";
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const connId = activeConnection?.connId ?? "";
  const openSqlTab = useDatabaseStore((s) => s.openSqlTab);
  const requestSqlTabExecute = useDatabaseStore((s) => s.requestSqlTabExecute);
  const { remove: removeSavedSql, getAll } = useSavedSqlStore();
  const allSaved = getAll();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");

  const connectionKey = activeConnection
    ? savedSqlConnectionKey(activeConnection.config)
    : "";
  const saved = useMemo(
    () => filterSavedSqlByConnectionKey(allSaved, connectionKey),
    [allSaved, connectionKey]
  );

  if (!embedded && !activeConnection) return null;

  const keyword = search.trim().toLowerCase();
  const filtered = saved.filter((item) =>
    `${item.name}\n${item.sql}`.toLowerCase().includes(keyword)
  );

  const applySql = (content: string, run: boolean) => {
    const sql = content.trim();
    if (!sql) return;

    if (embedded) {
      props.setEditorSql(sql);
      setOpen(false);
      if (run) setTimeout(() => props.requestExecute(), 100);
      return;
    }

    // 侧边栏始终新开 SQL 标签并写入内容；保持面板展开便于连续载入多条
    openSqlTab(connId, sql);
    if (run) {
      const { openTabs, activeTabIndex } = useDatabaseStore.getState();
      const tab = openTabs[activeTabIndex];
      if (tab?.type === "sql") requestSqlTabExecute(connId, tab.id);
    }
  };

  const emptyIcon = <FolderOpen className="text-primary" aria-hidden="true" />;

  return (
    <SidebarListPopover
        label="已保存的 SQL"
        icon={<FolderOpen />}
        count={saved.length}
        disabled={!activeConnection}
        searchPlaceholder="搜索名称或 SQL…"
        search={search}
        onSearchChange={setSearch}
        open={open}
        onOpenChange={setOpen}
        alignEdgeRef={embedded ? undefined : props.dropdownTreeEdgeRef}
      >
        {!activeConnection ? (
          <SidebarListEmpty icon={emptyIcon} title="请先建立数据库连接" />
        ) : saved.length === 0 ? (
          <SidebarListEmpty icon={emptyIcon} title="当前连接下暂无保存的 SQL">
            <span>
              在 SQL 编辑器中编写后点击「保存」或工具栏磁盘图标即可添加至此列表
            </span>
            {allSaved.length > 0 ? (
              <span>
                其他连接下仍有 {allSaved.length}{" "}
                条已保存项，切换对应连接后即可查看
              </span>
            ) : null}
          </SidebarListEmpty>
        ) : filtered.length === 0 ? (
          <SidebarListEmpty title="无匹配结果" />
        ) : (
          filtered.map((item) => (
            <div
              key={item.id}
              className="flex flex-col gap-1 rounded-md border border-solid border-border px-3 py-2"
            >
              <div className="flex items-center justify-between gap-2">
                <span className="min-w-0 font-semibold [overflow-wrap:anywhere]">
                  {item.name}
                </span>
                <span className="flex shrink-0">
                  <IconButton
                    label="加载已保存的 SQL"
                    hint="加载"
                    onClick={() => applySql(item.sql, false)}
                  >
                    <FolderOpen />
                  </IconButton>
                  <IconButton
                    label="加载并运行已保存的 SQL"
                    hint="加载并运行"
                    onClick={() => applySql(item.sql, true)}
                  >
                    <CirclePlay />
                  </IconButton>
                  <IconButton
                    label="删除已保存的 SQL"
                    hint="删除"
                    danger
                    onClick={() => removeSavedSql(item.id)}
                  >
                    <Trash2 />
                  </IconButton>
                </span>
              </div>
              <code
                className="line-clamp-2 break-all font-mono text-[11px] text-muted-foreground"
                title={item.sql}
              >
                {item.sql}
              </code>
            </div>
          ))
        )}
    </SidebarListPopover>
  );
}
