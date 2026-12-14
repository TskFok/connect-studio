import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { $req } from "../utils/dom";

export type BackupMode = "merge" | "replace";
type BackupTab = "export" | "import";

interface BackupCounts {
  terminal_connections: number;
  terminal_groups: number;
  database_connections: number;
  database_groups: number;
  redis_profiles: number;
  redis_tags: number;
  es_connections: number;
  es_ssh_profiles: number;
  es_requests: number;
  api_projects: number;
  api_modules: number;
  api_endpoints: number;
  api_favorites: number;
}

interface BackupDependencies {
  run: (command: string, args: Record<string, string>) => Promise<unknown>;
  flush: () => Promise<void | (() => void)>;
  reloadTerminal: (mode: BackupMode) => Promise<void> | void;
  reloadWorkspaces: (mode: BackupMode) => Promise<void> | void;
}

export function createBackupCoordinator(deps: BackupDependencies) {
  return {
    async export(path: string, password: string) {
      const resume = await deps.flush();
      try {
        return await deps.run("export_global_backup", { path, password }) as BackupCounts;
      } finally {
        resume?.();
      }
    },
    async import(path: string, password: string, mode: BackupMode) {
      const token = await deps.run("prepare_global_backup", { path, password }) as string;
      let resume: void | (() => void) = undefined;
      try {
        resume = await deps.flush();
        const counts = await deps.run("apply_global_backup", { token, mode }) as BackupCounts;
        const refreshErrors: string[] = [];
        for (const reload of [deps.reloadTerminal, deps.reloadWorkspaces]) {
          try {
            await reload(mode);
          } catch (error) {
            refreshErrors.push(String(error));
          }
        }
        return { counts, refreshErrors };
      } catch (error) {
        await deps.run("discard_global_backup", { token }).catch(() => undefined);
        throw error;
      } finally {
        resume?.();
      }
    },
  };
}

export function backupInputError(
  tab: BackupTab, password: string, confirmation: string, path: string, mode: BackupMode, confirmed: boolean,
): string | null {
  if (tab === "import" && !path) return "请选择整体备份文件。";
  if (!password.trim()) return "请输入备份密码。";
  if (tab === "export" && password !== confirmation) return "两次输入的密码不一致。";
  if (tab === "import" && mode === "replace" && !confirmed) return "请确认覆盖替换。";
  return null;
}

function defaultFilename() {
  const date = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  const day = [date.getFullYear(), date.getMonth() + 1, date.getDate()].map(pad).join("");
  const time = [date.getHours(), date.getMinutes(), date.getSeconds()].map(pad).join("");
  return `connect-studio-backup-${day}-${time}.json`;
}

function countsText(counts: BackupCounts): string[] {
  return [
    `终端 · ${counts.terminal_connections} 个连接，${counts.terminal_groups} 个分组`,
    `数据库 · ${counts.database_connections} 个连接，${counts.database_groups} 个分组`,
    `Redis · ${counts.redis_profiles} 个连接，${counts.redis_tags} 个标签`,
    `Elasticsearch · ${counts.es_connections} 个连接，${counts.es_ssh_profiles} 个 SSH 通道，${counts.es_requests} 条保存请求`,
    `接口 · ${counts.api_projects} 个项目，${counts.api_modules} 个模块，${counts.api_endpoints} 个接口，${counts.api_favorites} 条收藏`,
  ];
}

export function initGlobalBackup(deps: Omit<BackupDependencies, "run">) {
  const coordinator = createBackupCoordinator({ ...deps, run: invoke });
  const button = $req<HTMLButtonElement>("#backupBtn");
  const dialog = $req<HTMLDialogElement>("#backupDialog");
  const exportTab = $req<HTMLButtonElement>("#backupExportTab");
  const importTab = $req<HTMLButtonElement>("#backupImportTab");
  const exportForm = $req<HTMLFormElement>("#backupExportForm");
  const importForm = $req<HTMLFormElement>("#backupImportForm");
  const password = $req<HTMLInputElement>("#backupExportPassword");
  const confirmPassword = $req<HTMLInputElement>("#backupExportConfirm");
  const importPassword = $req<HTMLInputElement>("#backupImportPassword");
  const replace = $req<HTMLInputElement>("#backupReplace");
  const merge = $req<HTMLInputElement>("#backupMerge");
  const warning = $req("#backupReplaceWarning");
  const confirmReplace = $req<HTMLInputElement>("#backupConfirmReplace");
  const chooseFile = $req<HTMLButtonElement>("#backupChooseFile");
  const selectedFile = $req("#backupSelectedFile");
  const submitImport = $req<HTMLButtonElement>("#backupImportSubmit");
  const status = $req("#backupStatus");
  const details = $req("#backupCounts");
  const errorMessage = $req("#backupError");
  const closeButton = $req<HTMLButtonElement>("#backupClose");
  const filters = [{ name: "Connect Studio 备份（JSON）", extensions: ["json"] }];

  let selectedPath = "";
  let busy = false;

  const clearFeedback = () => {
    status.textContent = "";
    details.replaceChildren();
    details.hidden = true;
    errorMessage.textContent = "";
  };

  const syncControls = () => {
    warning.hidden = !replace.checked;
    confirmReplace.required = replace.checked;
    submitImport.disabled = busy || !selectedPath || (replace.checked && !confirmReplace.checked);
  };

  const changeTab = (tab: BackupTab) => {
    exportTab.setAttribute("aria-selected", String(tab === "export"));
    importTab.setAttribute("aria-selected", String(tab === "import"));
    exportTab.tabIndex = tab === "export" ? 0 : -1;
    importTab.tabIndex = tab === "import" ? 0 : -1;
    exportForm.hidden = tab !== "export";
    importForm.hidden = tab !== "import";
    clearFeedback();
  };

  const close = () => {
    if (!busy) dialog.close();
  };

  const run = async (operation: () => Promise<void>) => {
    if (busy) return;
    clearFeedback();
    busy = true;
    for (const control of [exportTab, importTab, closeButton, ...dialog.querySelectorAll<HTMLFieldSetElement>(".backup-fields")]) {
      control.disabled = true;
    }
    try {
      await operation();
    } catch (error) {
      errorMessage.textContent = error instanceof Error ? error.message : String(error);
      status.textContent = "";
    } finally {
      busy = false;
      for (const control of [exportTab, importTab, closeButton, ...dialog.querySelectorAll<HTMLFieldSetElement>(".backup-fields")]) {
        control.disabled = false;
      }
      syncControls();
    }
  };

  const showCounts = (label: string, counts: BackupCounts) => {
    status.textContent = label;
    details.replaceChildren(...countsText(counts).map((line) => {
      const item = document.createElement("li");
      item.textContent = line;
      return item;
    }));
    details.hidden = false;
  };

  button.addEventListener("click", () => {
    if (dialog.open) return;
    exportForm.reset();
    importForm.reset();
    selectedPath = "";
    selectedFile.textContent = "未选择文件";
    selectedFile.removeAttribute("title");
    changeTab("export");
    syncControls();
    dialog.showModal();
    password.focus();
  });
  closeButton.addEventListener("click", close);
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  dialog.addEventListener("close", () => {
    exportForm.reset();
    importForm.reset();
    button.focus();
  });
  exportTab.addEventListener("click", () => changeTab("export"));
  importTab.addEventListener("click", () => changeTab("import"));
  for (const tab of [exportTab, importTab]) {
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const next = tab === exportTab ? "import" : "export";
      changeTab(next);
      (next === "export" ? exportTab : importTab).focus();
    });
  }
  for (const input of [replace, merge]) {
    input.addEventListener("change", () => {
      confirmReplace.checked = false;
      syncControls();
    });
  }
  confirmReplace.addEventListener("change", syncControls);

  chooseFile.addEventListener("click", () => void run(async () => {
    const path = await open({ title: "选择整体备份文件", multiple: false, filters });
    if (typeof path !== "string") return;
    selectedPath = path;
    selectedFile.textContent = path;
    selectedFile.title = path;
    importPassword.value = "";
    confirmReplace.checked = false;
  }));

  exportForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(async () => {
      const validation = backupInputError("export", password.value, confirmPassword.value, "", "merge", false);
      if (validation) throw new Error(validation);
      const path = await save({ title: "导出整体备份", defaultPath: defaultFilename(), filters });
      if (!path) return;
      status.textContent = "正在加密并导出备份…";
      showCounts("备份已导出", await coordinator.export(path, password.value));
      exportForm.reset();
    });
  });
  importForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(async () => {
      const mode = replace.checked ? "replace" : "merge";
      const validation = backupInputError("import", importPassword.value, "", selectedPath, mode, confirmReplace.checked);
      if (validation) throw new Error(validation);
      status.textContent = "正在校验并还原备份…";
      const { counts, refreshErrors } = await coordinator.import(selectedPath, importPassword.value, mode);
      showCounts("备份已导入", counts);
      if (refreshErrors.length) {
        errorMessage.textContent = `备份已写入，工作台刷新遇到问题。 ${refreshErrors.join("；")}`;
      }
      importPassword.value = "";
      confirmReplace.checked = false;
    });
  });

  return { isOpen: () => dialog.open, close };
}
