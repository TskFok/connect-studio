export const APP_TEMPLATE = `
<svg width="0" height="0" style="position:absolute"><defs>
<symbol id="i-db" viewBox="0 0 16 16"><ellipse cx="8" cy="4" rx="5" ry="2"/><path d="M3 4v8c0 1.1 2.2 2 5 2s5-.9 5-2V4"/><path d="M3 8c0 1.1 2.2 2 5 2s5-.9 5-2"/></symbol>
<symbol id="i-ssh" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="2"/><path d="M5 6.5l2 1.5-2 1.5"/><path d="M8.5 10h3"/></symbol>
<symbol id="i-redis" viewBox="0 0 16 16"><path d="M8 2l5 2.8v5.6L8 13.2 3 10.4V4.8z"/><path d="M3 4.8l5 2.8 5-2.8M8 7.6v5.6"/></symbol>
<symbol id="i-es" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4"/><path d="M10.2 10.2L14 14"/></symbol>
<symbol id="i-api" viewBox="0 0 16 16"><path d="M14 2L7 9"/><path d="M14 2l-4 12-3-5-5-3z"/></symbol>
<symbol id="i-search" viewBox="0 0 16 16"><circle cx="7" cy="7" r="4"/><path d="M10.2 10.2L14 14"/></symbol>
<symbol id="i-sun" viewBox="0 0 16 16"><circle cx="8" cy="8" r="3"/><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1"/></symbol>
<symbol id="i-moon" viewBox="0 0 16 16"><path d="M13.2 10.1A5.6 5.6 0 0 1 5.9 2.8a5.6 5.6 0 1 0 7.3 7.3z"/></symbol>
<symbol id="i-plus" viewBox="0 0 16 16"><path d="M8 3v10M3 8h10"/></symbol>
<symbol id="i-play" viewBox="0 0 16 16"><path d="M4.5 3.2l8 4.8-8 4.8z"/></symbol>
<symbol id="i-more" viewBox="0 0 16 16"><circle cx="3.5" cy="8" r="1"/><circle cx="8" cy="8" r="1"/><circle cx="12.5" cy="8" r="1"/></symbol>
<symbol id="i-side" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M6 3v10"/></symbol>
<symbol id="i-x" viewBox="0 0 16 16"><path d="M4 4l8 8M12 4l-8 8"/></symbol>
<symbol id="i-back" viewBox="0 0 16 16"><path d="M10 3.5L5.5 8 10 12.5"/></symbol>
<symbol id="i-chevd" viewBox="0 0 16 16"><path d="M3.5 6L8 10.5 12.5 6"/></symbol>
<symbol id="i-table" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M2 6.5h12M6.5 6.5V13"/></symbol>
<symbol id="i-key" viewBox="0 0 16 16"><circle cx="5.5" cy="8" r="3"/><path d="M8.5 8H14M12 8v2.5M14 8v2"/></symbol>
<symbol id="i-folder" viewBox="0 0 16 16"><path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h2.6l1.4 1.6h5A1.5 1.5 0 0 1 14 6.1v5.4A1.5 1.5 0 0 1 12.5 13h-9A1.5 1.5 0 0 1 2 11.5z"/></symbol>
<symbol id="i-send" viewBox="0 0 16 16"><path d="M14 2L7 9"/><path d="M14 2l-4 12-3-5-5-3z"/></symbol>
<symbol id="i-check" viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-6.5"/></symbol>
<symbol id="i-link" viewBox="0 0 16 16"><path d="M6.5 9.5a3 3 0 0 0 4.2 0l2-2a3 3 0 0 0-4.2-4.2l-.8.8"/><path d="M9.5 6.5a3 3 0 0 0-4.2 0l-2 2a3 3 0 0 0 4.2 4.2l.8-.8"/></symbol>
<symbol id="i-tunnel" viewBox="0 0 16 16"><rect x="1.5" y="5.5" width="13" height="5" rx="2.5"/><path d="M5 5.5v5M11 5.5v5"/></symbol>
<symbol id="i-upload" viewBox="0 0 16 16"><path d="M8 11V3M4.5 6.5L8 3l3.5 3.5"/><path d="M2.5 12.5h11"/></symbol>
<symbol id="i-star" viewBox="0 0 16 16"><path d="M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6 4.2 13.6l.7-4.3-3.1-3 4.3-.6z" fill="currentColor" stroke="none"/></symbol>
<symbol id="i-lock" viewBox="0 0 16 16"><rect x="3" y="7" width="10" height="7" rx="1.8"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2"/></symbol>
<symbol id="i-alert" viewBox="0 0 16 16"><path d="M8 2.4L14.2 13H1.8L8 2.4z"/><path d="M8 6.6v3M8 11.1v.4"/></symbol>
<symbol id="i-refresh" viewBox="0 0 16 16"><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M13.6 2.4v3.3h-3.3"/></symbol>
<symbol id="i-split" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M8 3v10"/></symbol>
</defs></svg>

<div class="window">

  <!-- ============ 主侧边栏：三个工作台平级 ============ -->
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
      <button type="button" data-ws="data" class="is-on" aria-current="page" title="数据工作台 (2)">
        <svg class="ic"><use href="#i-db"/></svg>
        <span class="ws-lbl">数据</span>
        <span class="n">5</span>
      </button>
      <button type="button" data-ws="api" title="接口工作台 (3)">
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

    <!-- ================= 数据工作台 ================= -->
    <section class="view is-on" data-ws="data">

      <!-- 数据 · 家 -->
      <div class="view is-on" data-dview="home" style="flex-direction:column">
        <div class="home">
          <div class="home-inner" style="max-width:1360px">

            <div class="hello">
              <div>
                <h1>数据工作台</h1>
                <p id="statLine">加载中…</p>
              </div>
              <div style="display:flex;gap:8px">
                <button class="btn" id="openCmd2"><svg class="ic sm"><use href="#i-search"/></svg>命令<span class="kbd">⌘K</span></button>
                <button class="btn primary" id="newConn"><svg class="ic sm"><use href="#i-plus"/></svg>新建数据连接</button>
              </div>
            </div>

            <div class="toolbar">
              <div class="tsearch"><svg class="ic sm"><use href="#i-search"/></svg><input id="q" placeholder="搜索连接、地址、标签" /></div>
              <div class="filters" id="filters">
                <button class="fchip is-on" data-f="all">全部<span class="n" id="nAll">140</span></button>
                <button class="fchip" data-f="online">在线</button>
                <button class="fchip" data-f="tunnel">经隧道</button>
                <button class="fchip" data-f="local">本地</button>
                <button class="fchip bad" data-f="bad"><span class="dot"></span>异常<span class="n" id="nBad">0</span></button>
                <span class="sep"></span>
                <button class="fchip" data-f="mysql">MySQL</button>
                <button class="fchip" data-f="pg">PostgreSQL</button>
                <button class="fchip" data-f="redis">Redis</button>
                <button class="fchip" data-f="es">Elasticsearch</button>
              </div>
              <span class="spacer"></span>
              <select class="sorter" id="sorter">
                <option value="recent">按最近使用</option>
                <option value="name">按名称</option>
                <option value="lat">按延迟</option>
              </select>
              <span class="seg" id="viewSeg"><button data-v="list" class="is-on">列表</button><button data-v="card">卡片</button></span>
            </div>

            <div class="alertbar is-none" id="alertbar">
              <svg class="ic sm"><use href="#i-alert"/></svg>
              <span class="hd" id="alertHd">0 个连接异常</span>
              <span class="sep3"></span>
              <button class="sub" data-bad="timeout"><i style="background:var(--danger)"></i>超时 <span id="nTimeout">0</span></button>
              <button class="sub" data-bad="auth"><i style="background:var(--warn)"></i>认证失败 <span id="nAuth">0</span></button>
              <span class="note2" id="alertNote"></span>
              <span class="spacer"></span>
              <button class="btn sm" id="alertView">查看异常</button>
              <button class="btn sm" id="alertRetry"><svg class="ic sm"><use href="#i-refresh"/></svg>全部重试</button>
            </div>

            <div class="pinned" id="pinnedBlock">
              <div class="pinhead" id="pinToggle"><svg class="ic sm chev"><use href="#i-chevd"/></svg><svg class="ic sm" style="color:var(--warn)"><use href="#i-star"/></svg>置顶与最近<span class="note" id="pinNote">固定 6 个，不随分组折叠，也不受筛选影响</span></div>
              <div class="cards" id="pinned"></div>
              <div class="pinbar">
                <div class="items" id="pinChips"></div>
                <span class="hint" id="pinHint"></span>
              </div>
            </div>

            <div>
              <div class="grp-h"><svg class="ic sm"><use href="#i-folder"/></svg>全部连接<span class="note" id="allNote">按环境分组，默认折叠；展开后每组先渲染 8 行</span></div>
              <div id="groups"></div>
            </div>

            <div class="batchbar" id="batch">
              <span class="cnt" id="batchN">已选 0 个</span>
              <span class="spacer"></span>
              <button class="btn sm">移动到分组</button>
              <button class="btn sm">打标签</button>
              <button class="btn sm">导出</button>
              <button class="btn sm danger">删除</button>
              <button class="btn ghost sm" id="batchClear">取消</button>
            </div>
          </div>
        </div>
      </div>

      <!-- 数据 · 专注 -->
      <div class="view" data-dview="focus" style="flex-direction:column">
        <div class="crumbs">
          <span class="back" id="backHome"><svg class="ic sm"><use href="#i-back"/></svg>数据工作台</span>
          <span>/</span><span class="cur" id="crumbName">orders-db</span>
          <span class="chip ssh" id="crumbTunnel"><svg class="ic sm"><use href="#i-tunnel"/></svg>经 bastion 隧道</span>
          <span class="spacer"></span>
          <button class="btn ghost sm" id="toggleNav"><svg class="ic sm"><use href="#i-side"/></svg>对象导航<span class="kbd">⌘B</span></button>
        </div>
        <div class="focus-body">
          <aside class="side" id="dataSide">
            <div class="side-h" id="navTitle">表</div>
            <div class="side-b" id="navList"></div>
          </aside>
          <div class="center">
            <div class="pane pane-top">
              <div class="ptool">
                <span class="title" id="editorTitle">SQL 查询</span>
                <span class="meta" id="editorMeta">orders-db · MySQL 8.0</span>
                <span class="spacer"></span>
                <button class="btn primary sm" id="runBtn"><svg class="ic sm"><use href="#i-play"/></svg>运行<span class="kbd" style="background:rgba(255,255,255,.18);border-color:transparent;color:#fff">⌘⏎</span></button>
                <button class="btn ghost sm"><svg class="ic sm"><use href="#i-more"/></svg></button>
              </div>
              <div class="ro-bar is-off" id="roBar">
                <svg class="ic sm"><use href="#i-lock"/></svg>
                <span><b>只读连接</b> · 指向只读副本，<span id="roWords"></span>会被服务端拒绝</span>
                <span class="spacer"></span>
                <button class="btn ghost sm" id="roSwitch">改用读写连接</button>
              </div>
              <div class="editor" id="editor"></div>
            </div>
            <div class="gutter" id="gutterData" tabindex="0" role="separator" aria-orientation="horizontal" aria-label="调整编辑器与结果区的高度比例" title="拖拽调整比例 · 双击重置 · 聚焦后用方向键微调"><i></i><span class="tip"></span></div>
            <div class="pane pane-bottom">
              <div class="rtool">
                <span class="seg" id="resSeg"><button class="is-on">结果</button><button>执行历史</button><button>消息</button></span>
                <span class="spacer"></span>
                <div class="runstat" id="runstat">
                  <span class="st ok"><i></i>成功</span>
                  <span class="kv2"><span id="rsRowsLab">返回</span> <b id="rsRows">128</b> <span id="rsUnit">行</span></span>
                  <span class="sep2"></span>
                  <span class="kv2">耗时 <b id="rsTime">12</b> ms</span>
                  <span class="sep2"></span>
                  <span class="kv2">连接 <b id="rsLat">9</b> ms</span>
                  <span class="sep2"></span>
                  <span class="kv2"><b id="rsClock">15:58:12</b> 执行</span>
                </div>
                <button class="btn ghost sm">导出</button>
                <button class="btn ghost sm">复制为 CLI</button>
              </div>
              <div class="runbar" id="runbar"></div>
              <div class="rbody" id="rbody"></div>
            </div>
          </div>
          <aside class="inspector" id="insp">
            <div class="insp-inner">
              <div class="insp-h"><span id="inspTitle">行详情</span><button class="icon-btn" id="inspClose"><svg class="ic sm"><use href="#i-x"/></svg></button></div>
              <div class="insp-body" id="inspBody"></div>
            </div>
          </aside>
        </div>
      </div>
    </section>

    <!-- ================= 接口工作台（独立 React 工作区） ================= -->
    <section class="view api-ws" data-ws="api">
      <div id="apiWorkspaceRoot" class="api-workspace-mount"></div>
    </section>

    <!-- ============ 数据工作台内搜索（不跨工作台） ============ -->
    <div class="mask" id="palMask" style="padding-top:96px">
      <div class="palette">
        <div class="pal-in"><svg class="ic"><use href="#i-search"/></svg><input id="palInput" placeholder="搜索数据连接、表、key、索引" /></div>
        <div id="palList"></div>
        <div class="pal-foot"><span>仅搜索数据工作台</span><span>终端与接口请在各自工作台内查找</span><span class="spacer"></span><span class="kbd">Esc</span></div>
      </div>
    </div>

    <!-- ============ 新建数据连接对话框 ============ -->
    <div class="mask" id="dlgMask">
      <div class="dlg">
        <div class="dlg-h">
          <h2>新建数据连接</h2>
          <p>先选来源：复用终端工作台里已有的 SSH 主机，或本地直连</p>
          <div class="steps" id="steps">
            <span class="step is-on"><i>1</i>来源</span><span class="step-line"></span>
            <span class="step"><i>2</i>连接信息</span><span class="step-line"></span>
            <span class="step"><i>3</i>验证</span>
          </div>
        </div>
        <div class="dlg-b">
          <div>
            <div class="lbl">连接来源</div>
            <div class="srcs">
              <button class="src is-on" data-src="ssh">
                <div class="src-t"><span class="tile sm" style="background:var(--p-ssh)"><svg class="ic"><use href="#i-ssh"/></svg></span>基于已有 SSH 主机</div>
                <div class="src-d">复用终端工作台里的主机，自动建隧道</div>
              </button>
              <button class="src" data-src="local">
                <div class="src-t"><span class="tile sm" style="background:var(--text-3)"><svg class="ic"><use href="#i-link"/></svg></span>本地直连</div>
                <div class="src-d">本机可直接访问目标地址</div>
              </button>
            </div>
          </div>

          <div id="sshBlock">
            <div class="lbl">选择 SSH 主机 <span class="opt">来自终端工作台 · 隧道由所选主机承载，凭证变更后已派生的连接无需逐个修改</span></div>
            <div class="hosts">
              <div class="host is-on" data-host="bastion">
                <span class="tile sm" style="background:var(--p-ssh)"><svg class="ic"><use href="#i-ssh"/></svg></span>
                <div style="min-width:0"><div class="nm">bastion</div><div class="hs">10.0.0.5 · ed25519</div></div>
                <span class="tag chip ok" style="margin-left:auto"><span class="dot ok"></span>在线</span>
              </div>
              <div class="host" data-host="web01">
                <span class="tile sm" style="background:var(--p-ssh)"><svg class="ic"><use href="#i-ssh"/></svg></span>
                <div style="min-width:0"><div class="nm">web-01</div><div class="hs">10.0.1.11 · ed25519</div></div>
                <span class="tag chip ok" style="margin-left:auto"><span class="dot ok"></span>在线</span>
              </div>
              <div class="host" data-host="build">
                <span class="tile sm" style="background:var(--text-3)"><svg class="ic"><use href="#i-ssh"/></svg></span>
                <div style="min-width:0"><div class="nm">build-runner</div><div class="hs">10.0.1.40 · 密码</div></div>
                <span class="tag chip" style="margin-left:auto"><span class="dot off"></span>离线</span>
              </div>
            </div>
          </div>

          <div>
            <div class="lbl">数据库类型</div>
            <div class="types" id="types">
              <button class="ty is-on" data-t="mysql"><span class="tile sm" style="background:var(--p-db)"><svg class="ic"><use href="#i-db"/></svg></span>MySQL</button>
              <button class="ty" data-t="pg"><span class="tile sm" style="background:var(--p-db)"><svg class="ic"><use href="#i-db"/></svg></span>PostgreSQL</button>
              <button class="ty" data-t="redis"><span class="tile sm" style="background:var(--p-redis)"><svg class="ic"><use href="#i-redis"/></svg></span>Redis</button>
              <button class="ty" data-t="es"><span class="tile sm" style="background:var(--p-es)"><svg class="ic"><use href="#i-es"/></svg></span>Elasticsearch</button>
            </div>
          </div>

          <div>
            <div class="lbl">连接信息 <span class="opt" id="hostHint">目标地址填写跳板机内网可达的地址</span></div>
            <div class="fields" id="fields"></div>
          </div>

          <div class="adv" id="adv">
            <button class="adv-t" id="advT">
              <svg class="ic sm"><use href="#i-chevd"/></svg>高级选项
              <span class="sum">只读 · SSL · 超时 · 标签色 · 备注</span>
            </button>
            <div class="adv-b">
              <div class="fields">
                <div class="field"><div class="fl">权限</div><div class="inp">读写</div></div>
                <div class="field"><div class="fl">连接超时</div><div class="inp">10 秒</div></div>
                <div class="field"><div class="fl">SSL</div><div class="inp ph">不启用</div></div>
                <div class="field"><div class="fl">标签色</div><div class="inp ph">跟随类型</div></div>
                <div class="field full"><div class="fl">备注</div><div class="inp ph">可选</div></div>
              </div>
            </div>
          </div>
        </div>
        <div class="dlg-f">
          <div class="verify" id="verify"><span class="msg" id="vmsg">填写完成后先测试，通过才会写入连接列表</span></div>
          <button class="btn" id="dlgClose">取消</button>
          <button class="btn" id="testBtn">测试连接</button>
          <button class="btn primary" id="saveBtn">测试并保存</button>
        </div>
      </div>
    </div>

  </div>
</div>
`;
