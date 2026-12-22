import { useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Input } from "@/components/ui/input";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { useConnectionStore } from "../../stores/connectionStore";

interface NamedItem {
  id: string;
  name: string;
}

type DialogState =
  /** groupId 为 null 表示新建分组。 */
  | { kind: "group-name"; groupId: string | null; name: string }
  | { kind: "delete-group"; group: NamedItem }
  | { kind: "delete-connection"; connection: NamedItem };

/** 连接列表与连接首页共用的弹窗：分组命名、删除分组、删除连接。 */
export function useConnectionDialogs() {
  const {
    createConnectionGroup,
    renameConnectionGroup,
    deleteConnectionGroup,
    deleteSavedConnection,
  } = useConnectionStore();
  const [dialog, setDialog] = useState<DialogState | null>(null);
  const [savingGroup, setSavingGroup] = useState(false);
  const close = () => setDialog(null);

  const saveGroup = async (groupId: string | null, name: string) => {
    if (!name || savingGroup) return;
    setSavingGroup(true);
    try {
      if (groupId) {
        await renameConnectionGroup(groupId, name);
      } else {
        await createConnectionGroup(name);
      }
    } finally {
      setSavingGroup(false);
      close();
    }
  };

  let dialogs: ReactNode = null;
  if (dialog?.kind === "group-name") {
    const { groupId, name } = dialog;
    const trimmedName = name.trim();
    const save = () => void saveGroup(groupId, trimmedName);
    dialogs = (
      <WorkspaceDialog
        open
        title={groupId ? "重命名分组" : "新建分组"}
        panelClassName="max-w-md"
        dismissible={!savingGroup}
        confirmDisabled={!trimmedName || savingGroup}
        onConfirm={save}
        onClose={close}
        footer={
          <>
            <Button variant="outline" disabled={savingGroup} onClick={close}>
              取消
            </Button>
            <Button disabled={!trimmedName || savingGroup} onClick={save}>
              {groupId ? "保存" : "创建"}
            </Button>
          </>
        }
      >
        {/* 正文区域会裁剪溢出内容，留出焦点环的空间。 */}
        <div className="p-1">
          <Input
            autoFocus
            aria-label="分组名称"
            placeholder="分组名称"
            maxLength={40}
            value={name}
            onChange={(event) =>
              setDialog({ ...dialog, name: event.target.value })
            }
          />
        </div>
      </WorkspaceDialog>
    );
  } else if (dialog?.kind === "delete-group") {
    const { group } = dialog;
    dialogs = (
      <ConfirmDialog
        open
        title="删除分组？"
        confirmLabel="删除"
        destructive
        onCancel={close}
        onConfirm={() => {
          close();
          void deleteConnectionGroup(group.id);
        }}
      >
        删除分组“{group.name}”？组内连接会回到未分组。
      </ConfirmDialog>
    );
  } else if (dialog?.kind === "delete-connection") {
    const { connection } = dialog;
    dialogs = (
      <ConfirmDialog
        open
        title="删除连接？"
        confirmLabel="删除"
        destructive
        onCancel={close}
        onConfirm={() => {
          close();
          void deleteSavedConnection(connection.id);
        }}
      >
        确定要删除连接“{connection.name}”的配置吗？
      </ConfirmDialog>
    );
  }

  return {
    dialogs,
    openCreateGroup: () =>
      setDialog({ kind: "group-name", groupId: null, name: "" }),
    openRenameGroup: (group: NamedItem) =>
      setDialog({ kind: "group-name", groupId: group.id, name: group.name }),
    confirmDeleteGroup: (group: NamedItem) =>
      setDialog({ kind: "delete-group", group }),
    confirmDeleteConnection: (connection: NamedItem) =>
      setDialog({ kind: "delete-connection", connection }),
  };
}
