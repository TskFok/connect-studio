import { Settings } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { SearchInput } from "../../common/SearchInput";
import { searchColumns } from "../tableDataUtils";

/** 工具栏「列显示设置」：搜索、勾选显示/隐藏列，全部显示/全部隐藏。 */
export function ColumnVisibilityPopover({
  allColumnNames,
  hiddenColumns,
  searchText,
  onSearchTextChange,
  onToggleColumn,
  onShowAll,
  onHideAll,
}: {
  allColumnNames: string[];
  hiddenColumns: Set<string>;
  searchText: string;
  onSearchTextChange: (text: string) => void;
  onToggleColumn: (column: string) => void;
  onShowAll: () => void;
  onHideAll: () => void;
}) {
  const total = allColumnNames.length;
  const visible = total - hiddenColumns.size;
  const hasHidden = hiddenColumns.size > 0;
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="compact-icon"
          className="h-7 w-7 [&_svg]:size-3.5"
          title={
            hasHidden
              ? `列显示设置（已显示 ${visible}/${total} 列）`
              : "列显示设置"
          }
          aria-label={
            hasHidden
              ? `列显示设置，已显示 ${visible} 列，共 ${total} 列`
              : "列显示设置"
          }
        >
          <Settings />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        aria-label="列显示设置"
        collisionPadding={8}
        className="flex w-72 flex-col gap-2 p-3"
      >
        <div className="flex items-center justify-between">
          <span className="font-semibold">列显示设置</span>
          <span className="flex">
            <Button
              variant="link"
              size="compact-sm"
              className="px-1"
              onClick={onShowAll}
            >
              全部显示
            </Button>
            <Button
              variant="link"
              size="compact-sm"
              className="px-1"
              onClick={onHideAll}
            >
              全部隐藏
            </Button>
          </span>
        </div>
        {total > 10 && (
          <SearchInput
            className="flex-none"
            aria-label="搜索列名"
            placeholder="搜索列名..."
            value={searchText}
            onChange={onSearchTextChange}
          />
        )}
        <div className="flex max-h-[min(360px,50vh)] flex-col gap-1 overflow-y-auto">
          {searchColumns(allColumnNames, searchText).map((col) => (
            <Checkbox
              key={col}
              className="py-0.5 text-xs [overflow-wrap:anywhere]"
              checked={!hiddenColumns.has(col)}
              onChange={() => onToggleColumn(col)}
            >
              {col}
            </Checkbox>
          ))}
        </div>
      </PopoverContent>
    </Popover>
  );
}
