export const APP_TEMPLATE = `
<svg width="0" height="0" style="position:absolute"><defs>
<symbol id="i-db" viewBox="0 0 16 16"><ellipse cx="8" cy="4" rx="5" ry="2"/><path d="M3 4v8c0 1.1 2.2 2 5 2s5-.9 5-2V4"/><path d="M3 8c0 1.1 2.2 2 5 2s5-.9 5-2"/></symbol>
<symbol id="i-search" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4"/><path d="M10.2 10.2L14 14"/></symbol>
<symbol id="i-sidebar" viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="11" rx="2"/><path d="M6 2.5v11"/></symbol>
<symbol id="i-backup" viewBox="0 0 16 16"><path d="M6 11H3.5a2.5 2.5 0 0 1-.3-5A4.5 4.5 0 0 1 12 5a3 3 0 0 1 .5 6H10M8 7v7m-2-2 2 2 2-2"/></symbol>
<symbol id="i-info" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M8 7.5V11M8 5v.01"/></symbol>
<symbol id="i-sun" viewBox="0 0 16 16"><circle cx="8" cy="8" r="3"/><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1"/></symbol>
<symbol id="i-moon" viewBox="0 0 16 16"><path d="M13.2 10.1A5.6 5.6 0 0 1 5.9 2.8a5.6 5.6 0 1 0 7.3 7.3z"/></symbol>
</defs></svg>

<div class="window">

  <header class="app-titlebar" data-tauri-drag-region>
    <div class="tb-left" data-tauri-drag-region>
      <button type="button" class="icon-btn" id="sidebarToggleBtn" aria-label="切换侧边栏" title="切换侧边栏 (⌘B)">
        <svg class="ic" aria-hidden="true"><use href="#i-sidebar"/></svg>
      </button>
      <div class="tb-brand" title="Connect Studio" data-tauri-drag-region="deep">
        <span class="tb-mark"><svg class="ic" aria-hidden="true"><use href="#i-db"/></svg></span>
        <span class="tb-name">Connect Studio</span>
      </div>
    </div>
    <div class="tb-center" data-tauri-drag-region>
      <nav class="ws-segment cs-segmented" id="wsNav" aria-label="工作台切换">
        <button type="button" data-ws="term" title="终端工作台 (1)">
          <span class="dot ws-dot" aria-hidden="true"></span>
          <span class="ws-lbl">终端</span>
          <span class="ws-count" id="termBadge" data-empty>0</span>
        </button>
        <button type="button" data-ws="db" class="is-on" aria-current="page" title="数据库工作台 (2)">
          <span class="dot ws-dot" aria-hidden="true"></span>
          <span class="ws-lbl">数据库</span>
          <span class="ws-count" id="dbBadge" data-empty>0</span>
        </button>
        <button type="button" data-ws="redis" title="Redis 工作台 (3)">
          <span class="dot ws-dot" aria-hidden="true"></span>
          <span class="ws-lbl">Redis</span>
          <span class="ws-count" id="redisBadge" data-empty>0</span>
        </button>
        <button type="button" data-ws="es" title="Elasticsearch 工作台 (4)">
          <span class="dot ws-dot" aria-hidden="true"></span>
          <span class="ws-lbl">Elasticsearch</span>
          <span class="ws-count" id="esBadge" data-empty>0</span>
        </button>
        <button type="button" data-ws="api" title="接口工作台 (5)">
          <span class="dot ws-dot" aria-hidden="true"></span>
          <span class="ws-lbl">接口</span>
          <span class="ws-count" id="apiEndpointBadge" data-empty>0</span>
        </button>
      </nav>
    </div>
    <div class="tb-right" data-tauri-drag-region>
      <button type="button" class="tb-capsule" id="cmdBtn" aria-label="全局搜索" aria-controls="palMask" title="全局搜索 (Ctrl K)">
        <svg class="ic" aria-hidden="true"><use href="#i-search"/></svg>
        <kbd>Ctrl K</kbd>
      </button>
      <button type="button" class="tb-capsule" id="envBtn" title="当前环境：prod">
        <span class="dot ok" aria-hidden="true"></span>
        <b>prod</b>
      </button>
      <button type="button" class="icon-btn" id="introBtn" title="功能介绍" aria-label="功能介绍">
        <svg class="ic" aria-hidden="true"><use href="#i-info"/></svg>
      </button>
      <button type="button" class="icon-btn" id="backupBtn" title="整体导入 / 导出" aria-label="整体导入 / 导出">
        <svg class="ic" aria-hidden="true"><use href="#i-backup"/></svg>
      </button>
      <button type="button" class="icon-btn" id="themeBtn" title="切换主题" aria-label="切换主题">
        <svg class="ic" aria-hidden="true"><use href="#i-sun"/></svg>
      </button>
    </div>
  </header>

  <div class="stage">

    <!-- ================= 终端工作台（独立 React 工作区） ================= -->
    <section class="view term-ws" data-ws="term">
      <div id="terminalWorkspaceRoot" class="terminal-workspace-mount"></div>
    </section>

    <!-- ================= 数据库工作台（独立 React 工作区） ================= -->
    <section class="view db-ws is-on" data-ws="db">
      <div id="dbWorkspaceRoot" class="db-workspace-mount"></div>
    </section>

    <!-- ================= Redis 工作台（独立 React 工作区） ================= -->
    <section class="view redis-ws" data-ws="redis">
      <div id="redisWorkspaceRoot" class="redis-workspace-mount"></div>
    </section>

    <!-- ================= Elasticsearch 工作台（独立 React 工作区） ================= -->
    <section class="view es-ws" data-ws="es">
      <div id="esWorkspaceRoot" class="es-workspace-mount"></div>
    </section>

    <!-- ================= 接口工作台（独立 React 工作区） ================= -->
    <section class="view api-ws" data-ws="api">
      <div id="apiWorkspaceRoot" class="api-workspace-mount"></div>
    </section>

    <!-- ============ 快捷搜索（⌘K） ============ -->
    <div class="mask" id="palMask">
      <div class="palette">
        <div class="pal-in"><svg class="ic" aria-hidden="true"><use href="#i-search"/></svg><input id="palInput" aria-label="搜索连接" placeholder="搜索数据库、Redis、Elasticsearch 连接" /></div>
        <div id="palList"></div>
        <div class="pal-foot"><span id="palFootScope">搜索数据库、Redis 与 Elasticsearch</span><span>终端与接口请在各自工作台内查找</span><span class="spacer"></span><span class="kbd">Esc</span></div>
      </div>
    </div>

  </div>
</div>

<dialog id="introDialog" class="app-dialog intro-dialog" aria-labelledby="introTitle">
  <header class="app-dialog-header">
    <h2 id="introTitle">功能介绍</h2>
    <span id="introVersion" class="intro-version"></span>
    <button type="button" class="icon-btn app-dialog-close" id="introClose" aria-label="关闭功能介绍">×</button>
  </header>
  <div id="introTabs" class="cs-segmented app-dialog-tabs" role="tablist" aria-label="功能分类"></div>
  <div id="introPanel" class="intro-panel" role="tabpanel" tabindex="0"></div>
</dialog>

<dialog id="backupDialog" class="app-dialog backup-dialog" aria-labelledby="backupTitle">
  <header class="app-dialog-header">
    <h2 id="backupTitle">整体导入 / 导出</h2>
    <button type="button" class="icon-btn app-dialog-close" id="backupClose" aria-label="关闭整体备份">×</button>
  </header>
  <div class="cs-segmented app-dialog-tabs" role="tablist" aria-label="备份操作">
    <button type="button" role="tab" id="backupExportTab" aria-controls="backupExportPanel" aria-selected="true">导出全部</button>
    <button type="button" role="tab" id="backupImportTab" aria-controls="backupImportPanel" aria-selected="false" tabindex="-1">导入全部</button>
  </div>
  <form id="backupExportForm">
    <section id="backupExportPanel" role="tabpanel" aria-labelledby="backupExportTab">
      <fieldset class="backup-fields">
        <p>备份包含终端和数据库连接分组、Redis 连接与标签、Elasticsearch 连接与保存请求，以及接口项目和收藏。凭据和跨工作台 SSH 隧道关联会随文件一起加密保存。</p>
        <label class="backup-label">备份密码
          <input id="backupExportPassword" type="password" autocomplete="new-password" required>
        </label>
        <label class="backup-label">确认密码
          <input id="backupExportConfirm" type="password" autocomplete="new-password" required>
        </label>
        <button type="submit" class="btn primary backup-submit">导出备份文件</button>
      </fieldset>
    </section>
  </form>
  <form id="backupImportForm" hidden>
    <section id="backupImportPanel" role="tabpanel" aria-labelledby="backupImportTab">
      <fieldset class="backup-fields">
        <div class="backup-file">
          <button type="button" id="backupChooseFile" class="btn">选择备份文件</button>
          <span id="backupSelectedFile">未选择文件</span>
        </div>
        <label class="backup-label">备份密码
          <input id="backupImportPassword" type="password" autocomplete="current-password" required>
        </label>
        <fieldset class="backup-modes">
          <legend>导入模式</legend>
          <label><input type="radio" id="backupMerge" name="mode" value="merge" checked>
            <span><strong>合并导入（推荐）</strong><small>保留现有数据，追加备份内容并保持 SSH 引用。</small></span>
          </label>
          <label><input type="radio" id="backupReplace" name="mode" value="replace">
            <span><strong>覆盖替换</strong><small>清空五个工作台的现有配置与项目，再还原备份。</small></span>
          </label>
        </fieldset>
        <label id="backupReplaceWarning" class="backup-warning" hidden>
          <input type="checkbox" id="backupConfirmReplace">
          <span>我了解覆盖替换将清空当前五个工作台的现有配置与项目。</span>
        </label>
        <button type="submit" class="btn primary backup-submit" id="backupImportSubmit" disabled>导入备份文件</button>
      </fieldset>
    </section>
  </form>
  <div class="backup-feedback">
    <div id="backupStatus" role="status"></div>
    <ul id="backupCounts" hidden></ul>
    <div id="backupError" role="alert"></div>
  </div>
</dialog>
`;
