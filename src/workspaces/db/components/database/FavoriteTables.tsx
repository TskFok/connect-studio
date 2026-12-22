import { useMemo, useState, type RefObject } from "react";
import { FolderOpen, Star, Table2, Trash2 } from "lucide-react";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useFavoriteStore } from "../../stores/favoriteStore";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { favoriteConnectionKey } from "../../utils/favoriteConnection";
import { IconButton } from "../common/IconButton";
import { SidebarListEmpty, SidebarListPopover } from "./SidebarListPopover";

const favoriteIcon = (
  <Star className="fill-current text-warning" aria-hidden="true" />
);

export interface FavoriteTablesProps {
  /** 面板左边缘对齐的元素（数据库树容器）。 */
  dropdownTreeEdgeRef?: RefObject<HTMLElement | null>;
}

export function FavoriteTables({ dropdownTreeEdgeRef }: FavoriteTablesProps) {
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const tables = useDatabaseStore((s) => s.tables);
  const openTableTabs = useDatabaseStore((s) => s.openTableTabs);
  const allFavorites = useFavoriteStore((s) => s.favorites);
  const removeFavorite = useFavoriteStore((s) => s.removeFavorite);
  const clearFavoritesForConnection = useFavoriteStore(
    (s) => s.clearFavoritesForConnection
  );
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [confirmingClear, setConfirmingClear] = useState(false);

  const connId = activeConnection?.connId ?? "";
  const connectionId = activeConnection
    ? favoriteConnectionKey(activeConnection.config)
    : "";
  const isSchema =
    getDatabaseCapabilities(activeConnection?.config.database_type)
      .databaseObjectNoun === "schema";
  const favorites = useMemo(
    () => allFavorites.filter((item) => item.connectionId === connectionId),
    [allFavorites, connectionId]
  );

  if (!activeConnection) return null;

  const keyword = search.trim().toLowerCase();
  const filtered = favorites.filter((item) =>
    `${item.database}.${item.table}`.toLowerCase().includes(keyword)
  );

  return (
    <>
      <SidebarListPopover
        label="收藏"
        title="收藏的表"
        icon={favoriteIcon}
        count={favorites.length}
        searchPlaceholder={
          isSchema ? "搜索 schema 或表名…" : "搜索库名或表名…"
        }
        search={search}
        onSearchChange={setSearch}
        open={open}
        onOpenChange={setOpen}
        alignEdgeRef={dropdownTreeEdgeRef}
        headerActions={
          favorites.length > 0 ? (
            <>
              <IconButton
                label="打开全部收藏"
                disabled={!connId}
                onClick={() => openTableTabs(connId, favorites)}
              >
                <FolderOpen />
              </IconButton>
              <IconButton
                label="取消全部收藏"
                danger
                onClick={() => {
                  setOpen(false);
                  setConfirmingClear(true);
                }}
              >
                <Trash2 />
              </IconButton>
            </>
          ) : null
        }
      >
        {favorites.length === 0 ? (
          <SidebarListEmpty icon={favoriteIcon} title="暂无收藏">
            {isSchema
              ? "在 schema 概览的表列表中点击星标可添加收藏"
              : "在数据库概览的表列表中点击星标可添加收藏"}
          </SidebarListEmpty>
        ) : filtered.length === 0 ? (
          <SidebarListEmpty title="无匹配结果" />
        ) : (
          filtered.map((item) => {
            const name = `${item.database}.${item.table}`;
            const comment = tables[item.database]?.find(
              (table) => table.name === item.table
            )?.comment;
            return (
              <div
                key={name}
                className="flex items-start gap-1 rounded-md border border-solid border-border hover:bg-surface-subtle"
              >
                <button
                  type="button"
                  className="flex min-w-0 flex-1 items-start gap-1.5 rounded-md bg-transparent px-2.5 py-2 text-left leading-snug text-foreground ui-focus"
                  onClick={() => connId && openTableTabs(connId, [item])}
                >
                  <Table2
                    className="mt-0.5 h-3 w-3 shrink-0 text-success"
                    aria-hidden="true"
                  />
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    <span className="block">{name}</span>
                    {comment ? (
                      <span className="mt-0.5 block text-[11px] text-muted-foreground">
                        {comment}
                      </span>
                    ) : null}
                  </span>
                </button>
                <IconButton
                  className="mr-1 mt-1"
                  label={`取消收藏 ${name}`}
                  hint="取消收藏"
                  onClick={() =>
                    removeFavorite(item.connectionId, item.database, item.table)
                  }
                >
                  {favoriteIcon}
                </IconButton>
              </div>
            );
          })
        )}
      </SidebarListPopover>
      {confirmingClear ? (
        <ConfirmDialog
          open
          title="确定清空当前连接的收藏吗？"
          confirmLabel="清空"
          destructive
          onConfirm={() => {
            setConfirmingClear(false);
            clearFavoritesForConnection(connectionId);
          }}
          onCancel={() => setConfirmingClear(false)}
        >
          <p className="m-0">
            将移除「{activeConnection.config.name}」下的 {favorites.length}{" "}
            个收藏的表。
          </p>
          <p className="m-0 text-xs text-muted-foreground">
            仅影响本连接收藏；可随时在概览的表列表中点击星标再次添加。
          </p>
        </ConfirmDialog>
      ) : null}
    </>
  );
}
