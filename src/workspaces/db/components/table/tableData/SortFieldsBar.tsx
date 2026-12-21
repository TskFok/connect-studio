import { Button, Typography, Tooltip, Tag } from "antd";
import { ArrowUpOutlined, ArrowDownOutlined } from "../../common/icons";
import type {
  TableSortField as SortField,
} from "../../../stores/tableDataStore";

const { Text } = Typography;

/** 工具栏中的多列排序条：展示优先级，可调整顺序、移除单列或全部清空。 */
export function SortFieldsBar({
  sortFields,
  onRemove,
  onShiftPriority,
  onClear,
}: {
  sortFields: SortField[];
  onRemove: (column: string) => void;
  onShiftPriority: (index: number, delta: -1 | 1) => void;
  onClear: () => void;
}) {
  return (
    <Tooltip title="列头：单击主排序；Shift 或 ⌘+单击追加次要键。此处可调整优先级 (↑↓)、移除单列或全部清空。">
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 6,
          maxWidth: 480,
        }}
      >
        <Text type="secondary" style={{ fontSize: 12, flexShrink: 0 }}>
          排序
        </Text>
        {sortFields.map((f, idx) => (
          <Tag
            key={`${f.column}:${idx}`}
            style={{
              margin: 0,
              display: "inline-flex",
              alignItems: "center",
              gap: 2,
              fontSize: 12,
            }}
            closable
            onClose={(e) => {
              e.preventDefault();
              onRemove(f.column);
            }}
          >
            <span style={{ opacity: 0.75 }}>{idx + 1}.</span>
            <span>{f.column}</span>
            <span>{f.order === "ASC" ? "↑" : "↓"}</span>
            {sortFields.length > 1 ? (
              <span
                style={{ display: "inline-flex", marginLeft: 2 }}
                onClick={(ev) => ev.stopPropagation()}
              >
                <Tooltip title="提高优先级">
                  <Button
                    type="text"
                    size="small"
                    icon={<ArrowUpOutlined style={{ fontSize: 10 }} />}
                    disabled={idx === 0}
                    aria-label={`将「${f.column}」在排序中提前`}
                    onClick={() => onShiftPriority(idx, -1)}
                    style={{
                      width: 20,
                      height: 20,
                      minWidth: 20,
                      padding: 0,
                    }}
                  />
                </Tooltip>
                <Tooltip title="降低优先级">
                  <Button
                    type="text"
                    size="small"
                    icon={
                      <ArrowDownOutlined style={{ fontSize: 10 }} />
                    }
                    disabled={idx === sortFields.length - 1}
                    aria-label={`将「${f.column}」在排序中后移`}
                    onClick={() => onShiftPriority(idx, 1)}
                    style={{
                      width: 20,
                      height: 20,
                      minWidth: 20,
                      padding: 0,
                    }}
                  />
                </Tooltip>
              </span>
            ) : null}
          </Tag>
        ))}
        <Button
          size="small"
          type="link"
          style={{ padding: "0 4px", height: 22 }}
          onClick={onClear}
        >
          清空排序
        </Button>
      </span>
    </Tooltip>
  );
}
