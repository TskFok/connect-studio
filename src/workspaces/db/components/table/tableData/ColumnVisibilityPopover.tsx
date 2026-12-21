import { Button, Space, Typography, Tooltip, Checkbox, Popover } from "antd";
import { SafeInput } from "../../common/SafeInput";
import { SettingOutlined } from "../../common/icons";
import { searchColumns } from "../tableDataUtils";

const { Text } = Typography;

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
  return (
    <Popover
      trigger="click"
      title={
        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <span>列显示设置</span>
          <Space size={4}>
            <Button
              type="link"
              size="small"
              onClick={onShowAll}
            >
              全部显示
            </Button>
            <Button
              type="link"
              size="small"
              onClick={onHideAll}
            >
              全部隐藏
            </Button>
          </Space>
        </div>
      }
      content={
        <div style={{ width: 260 }}>
          {allColumnNames.length > 10 && (
            <SafeInput
              size="small"
              placeholder="搜索列名..."
              value={searchText}
              onChange={(e) => onSearchTextChange(e.target.value)}
              style={{ marginBottom: 8 }}
              allowClear
            />
          )}
          <div style={{ maxHeight: 360, overflowY: "auto" }}>
            {searchColumns(allColumnNames, searchText).map(
              (col) => (
                <div key={col} style={{ padding: "2px 0" }}>
                  <Checkbox
                    checked={!hiddenColumns.has(col)}
                    onChange={() => onToggleColumn(col)}
                  >
                    <Text style={{ fontSize: 12 }}>{col}</Text>
                  </Checkbox>
                </div>
              )
            )}
          </div>
        </div>
      }
    >
      <Tooltip
        title={
          hiddenColumns.size > 0
            ? `列显示设置（已显示 ${allColumnNames.length - hiddenColumns.size}/${allColumnNames.length} 列）`
            : "列显示设置"
        }
      >
        <Button
          icon={<SettingOutlined />}
          size="small"
          type="text"
          aria-label={
            hiddenColumns.size > 0
              ? `列显示设置，已显示 ${allColumnNames.length - hiddenColumns.size} 列，共 ${allColumnNames.length} 列`
              : "列显示设置"
          }
        />
      </Tooltip>
    </Popover>
  );
}
