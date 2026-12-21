import { Table, Button, Typography, Alert, Modal, Tooltip } from "antd";
import { SafeInput } from "../../common/SafeInput";
import { DeleteOutlined } from "../../common/icons";
import { type PendingChange } from "../../../stores/tableDataStore";
import { generateUpdateStatements } from "../../../utils/sqlUtils";
import { isStringColumnType } from "../../../utils/whereFilterUtils";
import {
  normalizeValue,
  displayVal,
  visualizeInvisibleChars,
} from "../tableDataUtils";
import { TemporalInput } from "../TemporalInput";
import { getTemporalKind } from "../../../utils/temporalValue";
import type { DatabaseType } from "../../../types";

const { Text } = Typography;

/** 提交修改前的确认弹窗：逐项查看/修改新值、移除单项，并预览即将执行的 SQL。 */
export function ReviewChangesModal({
  open,
  pendingChanges,
  pendingCount,
  submitLoading,
  showInvisibleChars,
  columnTypesByName,
  currentDatabaseType,
  database,
  table,
  onSubmit,
  onCancel,
  onUpdateValue,
  onRemove,
}: {
  open: boolean;
  pendingChanges: Map<string, PendingChange>;
  pendingCount: number;
  submitLoading: boolean;
  showInvisibleChars: boolean;
  columnTypesByName: Record<string, string>;
  currentDatabaseType: DatabaseType;
  database: string;
  table: string;
  onSubmit: () => void | Promise<void>;
  onCancel: () => void;
  onUpdateValue: (key: string, newValue: unknown) => void;
  onRemove: (key: string) => void;
}) {
  return (
    <Modal
      title={`确认提交修改 (${pendingCount} 项)`}
      open={open}
      onOk={onSubmit}
      onCancel={onCancel}
      confirmLoading={submitLoading}
      okText="全部提交"
      cancelText="取消"
      width={720}
      destroyOnHidden={false}
    >
      {pendingCount === 0 ? (
        <Alert type="info" message="没有待提交的修改" showIcon />
      ) : (
        <>
          <Table
            dataSource={Array.from(pendingChanges.entries()).map(
              ([key, change]) => ({ key, ...change })
            )}
            rowKey="key"
            size="small"
            pagination={false}
            scroll={{ y: 400 }}
            columns={[
              {
                title: "行标识",
                dataIndex: "primaryKeys",
                key: "pk",
                width: 140,
                render: (pks: Record<string, unknown>) => (
                  <Text style={{ fontSize: 11 }}>
                    {Object.entries(pks)
                      .map(([k, v]) => `${k}=${v}`)
                      .join(", ")}
                  </Text>
                ),
              },
              {
                title: "列名",
                dataIndex: "colName",
                key: "colName",
                width: 120,
                render: (name: string) => <Text code>{name}</Text>,
              },
              {
                title: "原始值",
                dataIndex: "oldValue",
                key: "oldValue",
                width: 130,
                render: (v: unknown) => (
                  <Text type="secondary" style={{ fontSize: 12 }}>
                    {showInvisibleChars && typeof v === "string"
                      ? visualizeInvisibleChars(displayVal(v))
                      : displayVal(v)}
                  </Text>
                ),
              },
              {
                title: "新值",
                key: "newValue",
                width: 160,
                render: (
                  _: unknown,
                  record: PendingChange & { key: string }
                ) => {
                  const temporalKind = getTemporalKind(
                    columnTypesByName[record.colName] ?? "",
                    currentDatabaseType
                  );
                  if (temporalKind) {
                    return (
                      <TemporalInput
                        kind={temporalKind}
                        label={record.colName}
                        size="small"
                        value={
                          record.newValue == null
                            ? ""
                            : String(record.newValue)
                        }
                        onChange={(text) =>
                          onUpdateValue(
                            record.key,
                            text === "" ? null : text
                          )
                        }
                      />
                    );
                  }
                  return (
                    <SafeInput
                      size="small"
                      value={
                        record.newValue === null
                          ? ""
                          : String(record.newValue)
                      }
                      onChange={(e) => {
                        const raw = e.target.value;
                        const val = normalizeValue(raw, record.oldValue, {
                          forceString: isStringColumnType(
                            columnTypesByName[record.colName] ?? ""
                          ),
                        });
                        onUpdateValue(record.key, val);
                      }}
                      style={{ fontSize: 12 }}
                    />
                  );
                },
              },
              {
                title: "",
                key: "action",
                width: 50,
                render: (_: unknown, record: { key: string }) => (
                  <Tooltip title="移除此项修改">
                    <Button
                      type="link"
                      size="small"
                      danger
                      icon={<DeleteOutlined />}
                      onClick={() => onRemove(record.key)}
                      style={{ padding: 0, minWidth: 0 }}
                    />
                  </Tooltip>
                ),
              },
            ]}
          />
          <div style={{ marginTop: 16 }}>
            <Text
              type="secondary"
              style={{ fontSize: 12, display: "block", marginBottom: 4 }}
            >
              即将执行的 SQL：
            </Text>
            <pre
              style={{
                margin: 0,
                padding: 12,
                background: "var(--bg-secondary)",
                borderRadius: 4,
                fontSize: 12,
                maxHeight: 120,
                overflow: "auto",
                whiteSpace: "pre-wrap",
                wordBreak: "break-all",
              }}
            >
              <code>
                {generateUpdateStatements(
                  database,
                  table,
                  Array.from(pendingChanges.values()).filter(
                    (c) => Object.keys(c.primaryKeys).length > 0
                  ),
                  currentDatabaseType
                )}
              </code>
            </pre>
          </div>
        </>
      )}
    </Modal>
  );
}
