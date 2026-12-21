import { Button, Space, Modal } from "antd";

/** 查看当前（或筛选后）数据查询对应的 SQL。 */
export function QuerySqlPreviewModal({
  open,
  filtered,
  sql,
  onClose,
  onCopy,
}: {
  open: boolean;
  filtered: boolean;
  sql: string;
  onClose: () => void;
  onCopy: () => void;
}) {
  return (
    <Modal
      title={filtered ? "筛选后的查询 SQL" : "当前查询 SQL"}
      open={open}
      onCancel={onClose}
      destroyOnHidden
      width={720}
      footer={
        <Space>
          <Button onClick={onClose}>关闭</Button>
          <Button type="primary" onClick={onCopy}>
            复制 SQL
          </Button>
        </Space>
      }
    >
      <pre
        style={{
          margin: 0,
          padding: 12,
          fontSize: 12,
          fontFamily: "monospace",
          whiteSpace: "pre-wrap",
          wordBreak: "break-all",
          backgroundColor: "var(--bg-elevated)",
          borderRadius: 6,
          maxHeight: "min(50vh, 360px)",
          overflow: "auto",
        }}
      >
        {sql}
      </pre>
    </Modal>
  );
}
