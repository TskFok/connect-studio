export const APP_TEMPLATE = `
<svg width="0" height="0" style="position:absolute"><defs>
<symbol id="i-db" viewBox="0 0 16 16"><ellipse cx="8" cy="4" rx="5" ry="2"/><path d="M3 4v8c0 1.1 2.2 2 5 2s5-.9 5-2V4"/><path d="M3 8c0 1.1 2.2 2 5 2s5-.9 5-2"/></symbol>
<symbol id="i-ssh" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="2"/><path d="M5 6.5l2 1.5-2 1.5"/><path d="M8.5 10h3"/></symbol>
<symbol id="i-redis" viewBox="0 0 16 16"><path d="M8 2l5 2.8v5.6L8 13.2 3 10.4V4.8z"/><path d="M3 4.8l5 2.8 5-2.8M8 7.6v5.6"/></symbol>
<symbol id="i-es" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4"/><path d="M10.2 10.2L14 14"/></symbol>
<symbol id="i-api" viewBox="0 0 16 16"><path d="M14 2L7 9"/><path d="M14 2l-4 12-3-5-5-3z"/></symbol>
<symbol id="i-search" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4"/><path d="M10.2 10.2L14 14"/></symbol>
<symbol id="i-backup" viewBox="0 0 16 16"><path d="M6 11H3.5a2.5 2.5 0 0 1-.3-5A4.5 4.5 0 0 1 12 5a3 3 0 0 1 .5 6H10M8 7v7m-2-2 2 2 2-2"/></symbol>
<symbol id="i-sun" viewBox="0 0 16 16"><circle cx="8" cy="8" r="3"/><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1"/></symbol>
<symbol id="i-moon" viewBox="0 0 16 16"><path d="M13.2 10.1A5.6 5.6 0 0 1 5.9 2.8a5.6 5.6 0 1 0 7.3 7.3z"/></symbol>
</defs></svg>

<div class="window">

  <!-- ============ 主侧边栏：五个工作台平级 ============ -->
  <aside class="app-rail" aria-label="主导航">
    <div class="logo" title="Connect Studio">
      <span class="mark"><svg class="ic"><use href="#i-db"/></svg></span>
    </div>
    <nav class="ws" id="wsNav" aria-label="工作台切换">
      <button type="button" data-ws="term" title="终端工作台 (1)">
        <svg class="ic"><use href="#i-ssh"/></svg>
        <span class="ws-lbl">终端</span>
        <span class="n" id="termBadge">0</span>
      </button>
      <button type="button" data-ws="db" class="is-on" aria-current="page" title="数据库工作台 (2)">
        <svg class="ic"><use href="#i-db"/></svg>
        <span class="ws-lbl">数据库</span>
        <span class="n" id="dbBadge">0</span>
      </button>
      <button type="button" data-ws="redis" title="Redis 工作台 (3)">
        <svg class="ic"><use href="#i-redis"/></svg>
        <span class="ws-lbl">Redis</span>
        <span class="n" id="redisBadge">0</span>
      </button>
      <button type="button" data-ws="es" title="Elasticsearch 工作台 (4)">
        <svg class="ic"><use href="#i-es"/></svg>
        <span class="ws-lbl is-compact">Elasticsearch</span>
        <span class="n" id="esBadge">0</span>
      </button>
      <button type="button" data-ws="api" title="接口工作台 (5)">
        <svg class="ic"><use href="#i-api"/></svg>
        <span class="ws-lbl">接口</span>
        <span class="n" id="apiEndpointBadge">0</span>
      </button>
    </nav>
    <div class="spacer"></div>
    <div class="rail-foot">
      <button type="button" class="env" id="envBtn" title="当前环境：prod">
        <span class="env-head"><span class="dot ok"></span><span class="env-k">环境</span></span>
        <b>prod</b>
      </button>
      <button type="button" class="icon-btn" id="backupBtn" title="整体导入 / 导出" aria-label="整体导入 / 导出">
        <svg class="ic" aria-hidden="true"><use href="#i-backup"/></svg>
      </button>
      <button type="button" class="icon-btn" id="themeBtn" title="切换主题" aria-label="切换主题">
        <svg class="ic"><use href="#i-sun"/></svg>
      </button>
    </div>
  </aside>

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
    <div class="mask" id="palMask" style="padding-top:96px">
      <div class="palette">
        <div class="pal-in"><svg class="ic"><use href="#i-search"/></svg><input id="palInput" placeholder="搜索数据库、Redis、Elasticsearch 连接" /></div>
        <div id="palList"></div>
        <div class="pal-foot"><span id="palFootScope">搜索数据库、Redis 与 Elasticsearch</span><span>终端与接口请在各自工作台内查找</span><span class="spacer"></span><span class="kbd">Esc</span></div>
      </div>
    </div>

  </div>
</div>

<dialog id="backupDialog" class="backup-dialog" aria-labelledby="backupTitle">
  <header class="backup-header">
    <h2 id="backupTitle">整体导入 / 导出</h2>
    <button type="button" class="icon-btn" id="backupClose" aria-label="关闭整体备份">×</button>
  </header>
  <div class="seg backup-tabs" role="tablist" aria-label="备份操作">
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
