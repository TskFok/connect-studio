import { Button, Space, Typography, Modal, Checkbox, Tag } from "antd";
import { SafeInput } from "../../common/SafeInput";
import { searchColumns } from "../tableDataUtils";
import type { useInsertStatementOutput } from "./useInsertStatementOutput";

const { Text } = Typography;

type InsertStatementOutput = ReturnType<typeof useInsertStatementOutput>;

/** 「复制为 INSERT 语句 / 导出选中行为 SQL」的列选择弹窗。 */
export function InsertStatementModal({
  output,
  primaryKeyColumns,
}: {
  output: InsertStatementOutput;
  primaryKeyColumns: string[];
}) {
  const {
    insertOutput,
    insertColumnNames,
    insertSelectedColumns,
    setInsertSelectedColumns,
    insertColumnSearch,
    setInsertColumnSearch,
    insertOutputLoading,
    savingSql,
    dismissInsertModal,
    confirmInsertOutput,
  } = output;
  return (
    <Modal
      title={
        insertOutput === "file" ? "导出选中行为 SQL" : "复制为 INSERT 语句"
      }
      open={insertOutput !== null}
      centered
      width={420}
      destroyOnHidden
      closable={!savingSql}
      maskClosable={!savingSql}
      keyboard={!savingSql}
      onCancel={dismissInsertModal}
      footer={
        <Space>
          <Button onClick={dismissInsertModal} disabled={savingSql}>
            取消
          </Button>
          <Button
            type="primary"
            loading={insertOutputLoading}
            disabled={
              insertSelectedColumns.length === 0 || insertOutputLoading
            }
            onClick={() => void confirmInsertOutput()}
          >
            {insertOutput === "file" ? "选择保存路径" : "复制"}
          </Button>
        </Space>
      }
    >
      <div
        style={{
          display: "flex",
          justifyContent: "flex-end",
          marginBottom: 8,
        }}
      >
        <Space size={4}>
          <Button
            type="link"
            size="small"
            onClick={() => setInsertSelectedColumns(insertColumnNames)}
          >
            全选
          </Button>
          <Button
            type="link"
            size="small"
            onClick={() => setInsertSelectedColumns([])}
          >
            全不选
          </Button>
        </Space>
      </div>
      {insertColumnNames.length > 10 && (
        <SafeInput
          size="small"
          placeholder="搜索列名..."
          value={insertColumnSearch}
          onChange={(e) => setInsertColumnSearch(e.target.value)}
          style={{ marginBottom: 8 }}
          allowClear
        />
      )}
      {insertColumnNames.length === 0 ? (
        <Text type="secondary" style={{ fontSize: 12 }}>
          没有可选择的列
        </Text>
      ) : null}
      <div style={{ maxHeight: 360, overflowY: "auto" }}>
        {searchColumns(insertColumnNames, insertColumnSearch).map((col) => (
          <div key={col} style={{ padding: "2px 0" }}>
            <Checkbox
              checked={insertSelectedColumns.includes(col)}
              onChange={() =>
                setInsertSelectedColumns((prev) =>
                  prev.includes(col)
                    ? prev.filter((name) => name !== col)
                    : [...prev, col]
                )
              }
            >
              <Text style={{ fontSize: 12 }}>{col}</Text>
              {primaryKeyColumns.includes(col) && (
                <Tag
                  color="gold"
                  style={{
                    marginInlineStart: 6,
                    fontSize: 10,
                    lineHeight: "16px",
                  }}
                >
                  主键
                </Tag>
              )}
            </Checkbox>
          </div>
        ))}
      </div>
    </Modal>
  );
}
