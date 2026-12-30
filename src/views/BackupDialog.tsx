import { useRef, useState, type FormEvent, type Ref } from "react";
import type { BackupCounts, BackupMode } from "../ipc/bindings";
import { pickOpenFile, pickSavePath } from "../services/localPaths";
import { backupInputError, countsText, defaultFilename, type BackupTab } from "./backup";
import { useShell } from "./shell";
import { handleTabKeys } from "./tabKeys";
import { useHostDialog, type HostDialogHandle } from "./useHostDialog";

const FILTERS = [{ name: "Connect Studio 备份（JSON）", extensions: ["json"] }];
const TABS = [
  { id: "export", label: "导出全部", elementId: "backupExportTab", panelId: "backupExportPanel" },
  { id: "import", label: "导入全部", elementId: "backupImportTab", panelId: "backupImportPanel" },
] as const;
const MODES = [
  { id: "merge", elementId: "backupMerge", title: "合并导入（推荐）", description: "保留现有数据，追加备份内容并保持 SSH 引用。" },
  { id: "replace", elementId: "backupReplace", title: "覆盖替换", description: "清空五个工作台的现有配置与项目，再还原备份。" },
] as const;

const NO_FEEDBACK = { status: "", counts: null as BackupCounts | null, error: "" };
const INITIAL = {
  ...NO_FEEDBACK,
  tab: "export" as BackupTab,
  path: "",
  mode: "merge" as BackupMode,
  confirmed: false,
  busy: false,
};

export function BackupDialog({ ref }: { ref: Ref<HostDialogHandle> }) {
  const { backup } = useShell();
  const [state, setState] = useState(INITIAL);
  const { tab, path, mode, confirmed, busy, status, counts, error } = state;
  const update = (patch: Partial<typeof INITIAL>) => setState((current) => ({ ...current, ...patch }));
  // 密码只留在输入框中，不进入组件状态。
  const exportPassword = useRef<HTMLInputElement>(null);
  const exportConfirm = useRef<HTMLInputElement>(null);
  const importPassword = useRef<HTMLInputElement>(null);
  const clearPasswords = (...inputs: (typeof importPassword)[]) => {
    for (const { current } of inputs) if (current) current.value = "";
  };
  const clearAllPasswords = () => clearPasswords(exportPassword, exportConfirm, importPassword);

  /** 界面更新之前就要生效，防止重复提交或在操作期间关闭。 */
  const running = useRef(false);
  const { close, dialogProps } = useHostDialog(ref, {
    reset() {
      setState(INITIAL);
      clearAllPasswords();
    },
    focus: () => exportPassword.current?.focus(),
    canClose: () => !running.current,
    onClosed: clearAllPasswords,
  });

  const run = async (operation: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    update({ ...NO_FEEDBACK, busy: true });
    try {
      await operation();
    } catch (reason) {
      update({ status: "", error: reason instanceof Error ? reason.message : String(reason) });
    } finally {
      running.current = false;
      update({ busy: false });
    }
  };

  const chooseFile = () => run(async () => {
    const selected = await pickOpenFile({ title: "选择整体备份文件", filters: FILTERS });
    if (!selected) return;
    update({ path: selected, confirmed: false });
    clearPasswords(importPassword);
  });

  const submitExport = () => run(async () => {
    const password = exportPassword.current!.value;
    const invalid = backupInputError("export", password, exportConfirm.current!.value, "", "merge", false);
    if (invalid) throw new Error(invalid);
    const target = await pickSavePath({ title: "导出整体备份", defaultName: defaultFilename(), filters: FILTERS });
    if (!target) return;
    update({ status: "正在加密并导出备份…" });
    update({ counts: await backup.export(target, password), status: "备份已导出" });
    clearPasswords(exportPassword, exportConfirm);
  });

  const submitImport = () => run(async () => {
    const password = importPassword.current!.value;
    const invalid = backupInputError("import", password, "", path, mode, confirmed);
    if (invalid) throw new Error(invalid);
    update({ status: "正在校验并还原备份…" });
    const result = await backup.import(path, password, mode);
    update({
      status: "备份已导入",
      counts: result.counts,
      error: result.refreshErrors.length ? `备份已写入，工作台刷新遇到问题。 ${result.refreshErrors.join("；")}` : "",
      confirmed: false,
    });
    clearPasswords(importPassword);
  });

  const onSubmit = (submit: () => Promise<void>) => (event: FormEvent) => {
    event.preventDefault();
    void submit();
  };
  const changeTab = (next: BackupTab) => update({ ...NO_FEEDBACK, tab: next });

  return (
    <dialog
      {...dialogProps}
      id="backupDialog"
      className="app-dialog backup-dialog"
      aria-labelledby="backupTitle"
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <header className="app-dialog-header">
        <h2 id="backupTitle">整体导入 / 导出</h2>
        <button type="button" className="icon-btn app-dialog-close" id="backupClose" aria-label="关闭整体备份" disabled={busy} onClick={close}>×</button>
      </header>
      <div className="cs-segmented app-dialog-tabs" role="tablist" aria-label="备份操作">
        {TABS.map(({ id, label, elementId, panelId }, index) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={elementId}
            aria-controls={panelId}
            aria-selected={tab === id}
            tabIndex={tab === id ? 0 : -1}
            disabled={busy}
            onClick={() => changeTab(id)}
            onKeyDown={(event) => handleTabKeys(event, index, (next) => changeTab(TABS[next].id))}
          >
            {label}
          </button>
        ))}
      </div>
      <form id="backupExportForm" hidden={tab !== "export"} onSubmit={onSubmit(submitExport)}>
        <section id="backupExportPanel" role="tabpanel" aria-labelledby="backupExportTab">
          <fieldset className="backup-fields" disabled={busy}>
            <p>备份包含终端和数据库连接分组、Redis 连接与标签、Elasticsearch 连接与保存请求，以及接口项目和收藏。凭据和跨工作台 SSH 隧道关联会随文件一起加密保存。</p>
            <label className="backup-label">备份密码
              <input ref={exportPassword} id="backupExportPassword" type="password" autoComplete="new-password" required />
            </label>
            <label className="backup-label">确认密码
              <input ref={exportConfirm} id="backupExportConfirm" type="password" autoComplete="new-password" required />
            </label>
            <button type="submit" className="btn primary backup-submit">导出备份文件</button>
          </fieldset>
        </section>
      </form>
      <form id="backupImportForm" hidden={tab !== "import"} onSubmit={onSubmit(submitImport)}>
        <section id="backupImportPanel" role="tabpanel" aria-labelledby="backupImportTab">
          <fieldset className="backup-fields" disabled={busy}>
            <div className="backup-file">
              <button type="button" id="backupChooseFile" className="btn" onClick={() => void chooseFile()}>选择备份文件</button>
              <span id="backupSelectedFile" title={path || undefined}>{path || "未选择文件"}</span>
            </div>
            <label className="backup-label">备份密码
              <input ref={importPassword} id="backupImportPassword" type="password" autoComplete="current-password" required />
            </label>
            <fieldset className="backup-modes">
              <legend>导入模式</legend>
              {MODES.map(({ id, elementId, title, description }) => (
                <label key={id}>
                  <input
                    type="radio"
                    id={elementId}
                    name="mode"
                    value={id}
                    checked={mode === id}
                    onChange={() => update({ mode: id, confirmed: false })}
                  />
                  <span><strong>{title}</strong><small>{description}</small></span>
                </label>
              ))}
            </fieldset>
            <label id="backupReplaceWarning" className="backup-warning" hidden={mode !== "replace"}>
              <input
                type="checkbox"
                id="backupConfirmReplace"
                checked={confirmed}
                required={mode === "replace"}
                onChange={(event) => update({ confirmed: event.target.checked })}
              />
              <span>我了解覆盖替换将清空当前五个工作台的现有配置与项目。</span>
            </label>
            <button
              type="submit"
              className="btn primary backup-submit"
              id="backupImportSubmit"
              disabled={busy || !path || (mode === "replace" && !confirmed)}
            >
              导入备份文件
            </button>
          </fieldset>
        </section>
      </form>
      <div className="backup-feedback">
        <div id="backupStatus" role="status">{status}</div>
        <ul id="backupCounts" hidden={!counts}>
          {counts && countsText(counts).map((line) => <li key={line}>{line}</li>)}
        </ul>
        <div id="backupError" role="alert">{error}</div>
      </div>
    </dialog>
  );
}
