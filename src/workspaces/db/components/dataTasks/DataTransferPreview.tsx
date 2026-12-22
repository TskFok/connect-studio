import type { ComponentProps } from "react";
import { Alert } from "@/components/ui/alert";
import { DataTaskPreviewView } from "./DataSyncPreview";
export function DataTransferPreview(
  props: ComponentProps<typeof DataTaskPreviewView>
) {
  return (
    <div className="flex flex-col gap-3">
      <Alert title="传输使用已读取的准确源行数；只复制数据，不删除源端。字段映射和无损类型转换已由后端预检。" />
      <DataTaskPreviewView {...props} showDiff={false} />
    </div>
  );
}
